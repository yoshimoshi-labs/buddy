//! Watched-folder transcription.
//!
//! A single background thread polls a user-chosen input directory, recursively
//! finds supported media files, and transcribes each *new, stable* file to the
//! mirrored path under an output directory — sources are left in place (§source
//! handling), and an already-processed set (keyed by path + size + mtime) keeps
//! them from being redone on the next scan or the next app launch.
//!
//! Polling (rather than an OS file-watch crate) is deliberate: it needs no new
//! dependency and gives the *stability check* for free — a file must be
//! unchanged across [`STABLE_SCANS`] consecutive scans before it's treated as
//! ready, which is a cheap guard against picking up a file mid-copy (the failure
//! mode called out in `docs/notes-from-buzz.md`).
//!
//! The heavy transcription reuses [`transcribe_to_file`], the same per-file
//! write path the file-upload batch worker uses. Processing is deferred while a
//! live recording or a manual file batch is active so the two never contend for
//! the Whisper engine — the files simply wait and are picked up on a later scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::audio::file::CancelToken;
use crate::session::{FolderWatchDto, SessionEvent, WatchEntryDto};
use crate::settings::FolderWatchConfig;
use crate::store::SessionStore;

use super::file_transcription::{
    format_ext, make_file_transcriber, transcribe_to_file, TranscribeOutcome,
};
use super::{EventSink, FileTranscriptionService, ModelService, SettingsService};

/// How often the worker rescans the input directory.
const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// A file must present the same `(size, mtime)` across this many consecutive
/// scans before it's transcribed — a cheap "finished copying" guard.
const STABLE_SCANS: u32 = 2;

/// Supported input media extensions (lower-cased comparison). Mirrors the
/// file-upload picker's filter.
const MEDIA_EXTS: &[&str] = &["wav", "mp3", "m4a"];

/// How many activity-log entries to retain for UI hydration.
const MAX_LOG_ENTRIES: usize = 200;

// ─── persisted processed-set ─────────────────────────────────────────────────

/// Identity of a file at a point in time. Two files with the same path but a
/// different size or mtime are treated as different work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct FileStat {
    size: u64,
    /// Seconds since the Unix epoch; `0` when the platform can't report mtime.
    mtime: u64,
}

impl FileStat {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Some(Self { size: meta.len(), mtime })
    }
}

/// The on-disk processed-set, a sidecar JSON file next to `settings.toml`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ProcessedState {
    /// Source path → the file identity that was successfully transcribed.
    processed: HashMap<String, FileStat>,
}

impl ProcessedState {
    fn path() -> Option<PathBuf> {
        crate::settings::config_dir().map(|d| d.join("folder-watch-state.json"))
    }

    fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else { return };
        match serde_json::to_vec_pretty(self) {
            Ok(bytes) => {
                if let Err(e) = std::fs::write(&path, bytes) {
                    log::warn!("folder-watch: failed to persist processed set: {e}");
                }
            }
            Err(e) => log::warn!("folder-watch: failed to serialize processed set: {e}"),
        }
    }
}

// ─── shared state ────────────────────────────────────────────────────────────

/// State shared between the worker thread and the service's command methods.
struct Shared {
    config: Option<FolderWatchConfig>,
    /// Most-recent-first activity log, bounded to [`MAX_LOG_ENTRIES`].
    entries: Vec<WatchEntryDto>,
    /// Files successfully transcribed (persisted across launches).
    processed: ProcessedState,
    /// In-flight stability tracking: path → (last seen identity, consecutive
    /// unchanged-scan count). Cleared once a file is processed. Not persisted.
    pending: HashMap<String, (FileStat, u32)>,
}

pub struct FolderWatchService {
    shared: Arc<Mutex<Shared>>,
    /// Whether the worker should actively scan+process.
    enabled: Arc<AtomicBool>,
    /// Set once at shutdown so the worker loop exits.
    stop: Arc<AtomicBool>,
    /// Cancels the file currently being transcribed (fired on disable/shutdown).
    current_cancel: Arc<Mutex<Option<CancelToken>>>,
}

impl FolderWatchService {
    /// Build the service, hydrate config + processed-set from disk, and spawn the
    /// worker thread. The worker idles until [`enabled`](Self::set_config) is set,
    /// so construction is cheap even when the feature is off.
    pub fn new(
        store: Arc<SessionStore>,
        sink: Arc<dyn EventSink>,
        models: Arc<ModelService>,
        settings: Arc<SettingsService>,
        recording_active: Arc<AtomicBool>,
        file_transcription: Arc<FileTranscriptionService>,
    ) -> Arc<Self> {
        let config = settings.get().folder_watch;
        let enabled = Arc::new(AtomicBool::new(
            config.as_ref().map(|c| c.enabled).unwrap_or(false),
        ));
        let shared = Arc::new(Mutex::new(Shared {
            config,
            entries: Vec::new(),
            processed: ProcessedState::load(),
            pending: HashMap::new(),
        }));

        let svc = Arc::new(Self {
            shared: Arc::clone(&shared),
            enabled: Arc::clone(&enabled),
            stop: Arc::new(AtomicBool::new(false)),
            current_cancel: Arc::new(Mutex::new(None)),
        });

        let worker = Worker {
            shared,
            enabled,
            stop: Arc::clone(&svc.stop),
            current_cancel: Arc::clone(&svc.current_cancel),
            store,
            sink,
            models,
            settings,
            recording_active,
            file_transcription,
        };
        std::thread::Builder::new()
            .name("folder-watch".into())
            .spawn(move || worker.run())
            .expect("spawn folder-watch thread");

        svc
    }

    /// The current watch state, for initial UI hydration. Live changes to the
    /// activity log arrive as [`SessionEvent::WatchEntryUpdate`].
    pub fn status(&self) -> FolderWatchDto {
        let shared = self.shared.lock().unwrap();
        let (input, output, format) = match &shared.config {
            Some(c) => (Some(c.input.clone()), Some(c.output.clone()), c.format.clone()),
            None => (None, None, "txt".to_string()),
        };
        FolderWatchDto {
            enabled: self.enabled.load(Ordering::Relaxed),
            input,
            output,
            format,
            entries: shared.entries.clone(),
        }
    }

    /// Set the watched folders / format / enabled state, persist to settings, and
    /// (de)activate the worker. Disabling cancels any in-flight file promptly.
    pub fn set_config(
        &self,
        settings: &SettingsService,
        input: String,
        output: String,
        format: String,
        enabled: bool,
    ) -> Result<(), String> {
        if enabled {
            if input.is_empty() || output.is_empty() {
                return Err("Choose both an input and an output folder".to_string());
            }
            if !Path::new(&input).is_dir() {
                return Err(format!("Input folder does not exist: {input}"));
            }
            if !Path::new(&output).is_dir() {
                return Err(format!("Output folder does not exist: {output}"));
            }
        }

        let config = FolderWatchConfig { input, output, format, enabled };
        settings.update(|s| s.folder_watch = Some(config.clone()))?;

        {
            let mut shared = self.shared.lock().unwrap();
            // A folder/format change invalidates the in-flight stability tracking.
            shared.pending.clear();
            shared.config = Some(config);
        }
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.cancel_current();
        }
        Ok(())
    }

    /// Stop the worker for good (window close). Aborts any in-flight file.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.enabled.store(false, Ordering::SeqCst);
        self.cancel_current();
    }

    fn cancel_current(&self) {
        if let Some(token) = self.current_cancel.lock().unwrap().as_ref() {
            token.store(true, Ordering::SeqCst);
        }
    }
}

// ─── worker ──────────────────────────────────────────────────────────────────

/// Everything the background thread owns. Kept separate from the service handle
/// so the service's public methods don't accidentally touch worker-only state.
struct Worker {
    shared: Arc<Mutex<Shared>>,
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    current_cancel: Arc<Mutex<Option<CancelToken>>>,
    store: Arc<SessionStore>,
    sink: Arc<dyn EventSink>,
    models: Arc<ModelService>,
    settings: Arc<SettingsService>,
    recording_active: Arc<AtomicBool>,
    file_transcription: Arc<FileTranscriptionService>,
}

impl Worker {
    fn run(self) {
        while !self.stop.load(Ordering::Relaxed) {
            if self.enabled.load(Ordering::Relaxed) {
                self.tick();
            }
            // Sleep in short slices so shutdown/disable is observed promptly.
            let mut slept = Duration::ZERO;
            while slept < POLL_INTERVAL && !self.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                slept += Duration::from_millis(100);
            }
        }
    }

    /// One scan: find ready files and, if not busy, transcribe them.
    fn tick(&self) {
        let Some(config) = self.shared.lock().unwrap().config.clone() else { return };
        let input = PathBuf::from(&config.input);
        let output = PathBuf::from(&config.output);
        if !input.is_dir() {
            return;
        }

        // Recursively collect candidate media files, skipping the output tree so
        // generated transcripts (and any move/copy churn there) never feed back in.
        let mut candidates = Vec::new();
        collect_media(&input, &output, &mut candidates);

        let ready = self.advance_stability(&candidates);
        if ready.is_empty() {
            return;
        }

        // Defer while a live recording or manual batch holds the engine; the
        // ready files stay ready (still in `pending` as stable) for the next tick.
        if self.recording_active.load(Ordering::Relaxed) || self.file_transcription.is_active() {
            return;
        }

        self.process_ready(&config, &input, &output, ready);
    }

    /// Update per-file stability counters against the current scan and return the
    /// files that are now ready (unchanged for [`STABLE_SCANS`] scans and not
    /// already processed).
    fn advance_stability(&self, candidates: &[PathBuf]) -> Vec<PathBuf> {
        let mut shared = self.shared.lock().unwrap();
        let mut ready = Vec::new();
        for path in candidates {
            let Some(stat) = FileStat::of(path) else { continue };
            let key = path.to_string_lossy().to_string();

            // Already transcribed at this exact identity → nothing to do.
            if shared.processed.processed.get(&key) == Some(&stat) {
                continue;
            }

            let entry = shared.pending.entry(key).or_insert((stat, 0));
            if entry.0 == stat {
                entry.1 += 1;
            } else {
                *entry = (stat, 1); // changed since last scan; restart the count
            }
            if entry.1 >= STABLE_SCANS {
                ready.push(path.clone());
            }
        }
        ready
    }

    /// Transcribe each ready file sequentially, mirroring its path into the
    /// output tree. Rechecks the enabled/stop/busy gates between files so a
    /// disable or shutdown mid-run stops promptly.
    fn process_ready(
        &self,
        config: &FolderWatchConfig,
        input: &Path,
        output: &Path,
        ready: Vec<PathBuf>,
    ) {
        let format = match config.format.as_str() {
            "md" => crate::session::Format::Md,
            _ => crate::session::Format::Txt,
        };
        let settings = self.settings.get();
        let transcriber =
            match make_file_transcriber(settings.transcription_engine, &self.models, &settings) {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("folder-watch: engine unavailable: {e}");
                    return;
                }
            };

        for path in ready {
            if self.stop.load(Ordering::Relaxed)
                || !self.enabled.load(Ordering::Relaxed)
                || self.recording_active.load(Ordering::Relaxed)
                || self.file_transcription.is_active()
            {
                return;
            }

            let out_path = mirrored_output(input, output, &path, format_ext(format));
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();

            let cancel: CancelToken = Arc::new(AtomicBool::new(false));
            *self.current_cancel.lock().unwrap() = Some(Arc::clone(&cancel));
            self.emit(&path, &name, "running", Some(0.0), None, None);

            let mut on_progress = |p: f32| {
                self.emit(&path, &name, "running", Some(p), None, None);
            };
            let outcome = transcribe_to_file(
                &self.store,
                transcriber.as_ref(),
                &path,
                &out_path,
                format,
                &cancel,
                &mut on_progress,
            );
            *self.current_cancel.lock().unwrap() = None;

            match outcome {
                TranscribeOutcome::Done(written) => {
                    self.mark_processed(&path);
                    self.emit(
                        &path,
                        &name,
                        "done",
                        None,
                        Some(written.to_string_lossy().to_string()),
                        None,
                    );
                }
                TranscribeOutcome::Failed(message) => {
                    // Record the identity so a persistently-bad file isn't retried
                    // every scan; a later edit (new mtime/size) makes it eligible again.
                    self.mark_processed(&path);
                    self.emit(&path, &name, "failed", None, None, Some(message));
                }
                TranscribeOutcome::Cancelled => {
                    // Leave it out of the processed set so it's retried once the
                    // watcher is re-enabled; drop the log entry.
                    self.remove_entry(&path);
                    return;
                }
            }
        }
    }

    /// Record a source path's current identity in the persisted processed-set,
    /// clear its stability tracking, and flush to disk.
    fn mark_processed(&self, path: &Path) {
        let key = path.to_string_lossy().to_string();
        let Some(stat) = FileStat::of(path) else { return };
        let mut shared = self.shared.lock().unwrap();
        shared.pending.remove(&key);
        shared.processed.processed.insert(key, stat);
        shared.processed.save();
    }

    /// Upsert an activity-log entry (by path) to the front of the log and emit it.
    fn emit(
        &self,
        path: &Path,
        name: &str,
        status: &str,
        progress: Option<f32>,
        output: Option<String>,
        error: Option<String>,
    ) {
        let path_str = path.to_string_lossy().to_string();
        let dto = WatchEntryDto {
            path: path_str.clone(),
            name: name.to_string(),
            status: status.to_string(),
            progress,
            output,
            error,
        };
        {
            let mut shared = self.shared.lock().unwrap();
            shared.entries.retain(|e| e.path != path_str);
            shared.entries.insert(0, dto.clone());
            shared.entries.truncate(MAX_LOG_ENTRIES);
        }
        self.sink.emit_session(&SessionEvent::WatchEntryUpdate { entry: dto });
    }

    fn remove_entry(&self, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        self.shared.lock().unwrap().entries.retain(|e| e.path != path_str);
    }
}

// ─── path helpers ────────────────────────────────────────────────────────────

/// Recursively collect supported media files under `dir`, skipping hidden
/// entries and anything inside `skip` (the output tree).
fn collect_media(dir: &Path, skip: &Path, out: &mut Vec<PathBuf>) {
    if dir == skip {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue; // skip hidden files/dirs
        }
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_dir() {
            collect_media(&path, skip, out);
        } else if file_type.is_file() && is_media(&path) {
            out.push(path);
        }
    }
}

fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| MEDIA_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Map an input file to its transcript path under the output tree, preserving the
/// subfolder structure relative to `input`. Falls back to a flat filename if the
/// path isn't under `input`.
fn mirrored_output(input: &Path, output: &Path, file: &Path, ext: &str) -> PathBuf {
    let rel = file
        .strip_prefix(input)
        .unwrap_or_else(|_| Path::new(file.file_name().unwrap_or(file.as_os_str())));
    output.join(rel).with_extension(ext)
}

// ─── tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_media_matches_supported_extensions_case_insensitively() {
        assert!(is_media(Path::new("a.wav")));
        assert!(is_media(Path::new("a.MP3")));
        assert!(is_media(Path::new("dir/b.m4a")));
        assert!(!is_media(Path::new("a.txt")));
        assert!(!is_media(Path::new("a")));
    }

    #[test]
    fn mirrored_output_preserves_subtree() {
        let input = Path::new("/in");
        let output = Path::new("/out");
        assert_eq!(
            mirrored_output(input, output, Path::new("/in/sub/a.mp3"), "txt"),
            PathBuf::from("/out/sub/a.txt"),
        );
        assert_eq!(
            mirrored_output(input, output, Path::new("/in/a.wav"), "md"),
            PathBuf::from("/out/a.md"),
        );
    }

    #[test]
    fn collect_media_recurses_and_skips_hidden_and_output() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("a.wav"), b"x").unwrap();
        std::fs::write(root.join("sub/b.mp3"), b"x").unwrap();
        std::fs::write(root.join("note.txt"), b"x").unwrap();
        std::fs::write(root.join(".secret.wav"), b"x").unwrap();
        std::fs::write(root.join(".hidden/c.wav"), b"x").unwrap();
        std::fs::write(root.join("out/d.wav"), b"x").unwrap();

        let mut found = Vec::new();
        collect_media(root, &root.join("out"), &mut found);
        let mut names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["a.wav", "b.mp3"]);
    }
}
