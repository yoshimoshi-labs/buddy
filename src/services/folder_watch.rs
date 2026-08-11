//! Watched-folder transcription.
//!
//! A single background thread polls each of the user's **watch rules** — a rule
//! pairs an input directory with a mirrored output directory — recursively finds
//! supported media files, and transcribes each *new, stable* file to the mirrored
//! path under that rule's output. Sources are left in place, and a per-rule
//! already-processed set (keyed by path + size + mtime) keeps files from being
//! redone on the next scan or the next app launch.
//!
//! The set is keyed **per rule**, so the same filename living under two rules is
//! tracked — and transcribed — independently.
//!
//! Polling (rather than an OS file-watch crate) is deliberate: it needs no new
//! dependency and gives the *stability check* for free — a file must be
//! unchanged across [`STABLE_SCANS`] consecutive scans before it's treated as
//! ready, which is a cheap guard against picking up a file mid-copy (the failure
//! mode called out in `docs/notes-from-buzz.md`).
//!
//! The heavy transcription reuses [`transcribe_to_file`], the same per-file
//! write path the file-upload batch worker uses. Only one file transcribes at a
//! time across *all* rules: processing is also deferred while a live recording or
//! a manual file batch is active so the three never contend for the Whisper
//! engine — the files simply wait and are picked up on a later scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::audio::file::CancelToken;
use crate::session::{FolderWatchDto, SessionEvent, WatchEntryDto, WatchRuleDto};
use crate::settings::{derive_watch_rule_name, new_watch_rule_id, FolderWatchConfig};
use crate::store::SessionStore;

use super::file_transcription::{
    format_ext, make_file_transcriber, transcribe_to_file, TranscribeOutcome,
};
use super::{EventSink, FileTranscriptionService, ModelService, SettingsService};

/// How often the worker rescans the input directories.
const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// A file must present the same `(size, mtime)` across this many consecutive
/// scans before it's transcribed — a cheap "finished copying" guard.
const STABLE_SCANS: u32 = 2;

/// Supported input media extensions (lower-cased comparison). Mirrors the
/// file-upload picker's filter.
const MEDIA_EXTS: &[&str] = &["wav", "mp3", "m4a"];

/// How many activity-log entries to retain (in total, across rules) for UI
/// hydration.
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
///
/// Nested `rule_id → (source path → identity)` so each rule tracks its own work.
/// The single-watcher era stored a *flat* `path → identity` map; [`load`] detects
/// that shape and stashes it in [`legacy`](Self::legacy) for the service to
/// reassign to the migrated rule by input-prefix (see [`migrate_legacy`]).
#[derive(Debug, Default, Serialize, Deserialize)]
struct ProcessedState {
    /// rule id → (source path → the identity that was successfully transcribed).
    #[serde(default)]
    processed: HashMap<String, HashMap<String, FileStat>>,
    /// Legacy flat set awaiting reassignment to rules; never serialized.
    #[serde(skip)]
    legacy: Option<HashMap<String, FileStat>>,
}

impl ProcessedState {
    fn path() -> Option<PathBuf> {
        crate::settings::config_dir().map(|d| d.join("folder-watch-state.json"))
    }

    fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        let Ok(bytes) = std::fs::read(&path) else { return Self::default() };

        // New (nested) format.
        if let Ok(state) = serde_json::from_slice::<ProcessedState>(&bytes) {
            return state;
        }
        // Legacy flat format `{ "processed": { path: {size,mtime} } }` — its map
        // values are file stats, not per-rule maps, so the nested decode above
        // fails and we land here.
        #[derive(Deserialize)]
        struct LegacyFlat {
            #[serde(default)]
            processed: HashMap<String, FileStat>,
        }
        if let Ok(flat) = serde_json::from_slice::<LegacyFlat>(&bytes) {
            return Self { processed: HashMap::new(), legacy: Some(flat.processed) };
        }
        Self::default()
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

    /// Reassign a legacy flat processed-set to its owning rules by input-prefix:
    /// each recorded path lives under exactly one rule's input tree. Paths under
    /// no current rule are dropped (that watcher no longer exists). No-op when
    /// there's no legacy data. Does not persist — the caller flushes once.
    fn migrate_legacy(&mut self, rules: &[FolderWatchConfig]) {
        let Some(flat) = self.legacy.take() else { return };
        for (path, stat) in flat {
            if let Some(rule) = rules.iter().find(|r| Path::new(&path).starts_with(&r.input)) {
                self.processed
                    .entry(rule.id.clone())
                    .or_default()
                    .insert(path, stat);
            }
        }
    }

    /// The recorded identity for `path` under `rule_id`, if any.
    fn get(&self, rule_id: &str, path: &str) -> Option<FileStat> {
        self.processed.get(rule_id).and_then(|m| m.get(path)).copied()
    }

    fn insert(&mut self, rule_id: &str, path: String, stat: FileStat) {
        self.processed.entry(rule_id.to_string()).or_default().insert(path, stat);
    }

    fn remove_rule(&mut self, rule_id: &str) {
        self.processed.remove(rule_id);
    }
}

// ─── shared state ────────────────────────────────────────────────────────────

/// State shared between the worker thread and the service's command methods.
struct Shared {
    /// All configured rules (mirrors `Settings::folder_watch_rules`).
    rules: Vec<FolderWatchConfig>,
    /// Most-recent-first activity log across all rules, bounded to
    /// [`MAX_LOG_ENTRIES`]. Each entry is tagged with its `rule_id`.
    entries: Vec<WatchEntryDto>,
    /// Files successfully transcribed, keyed per rule (persisted across launches).
    processed: ProcessedState,
    /// In-flight stability tracking: `(rule_id, path)` → (last seen identity,
    /// consecutive unchanged-scan count). Cleared once a file is processed. Not
    /// persisted.
    pending: HashMap<(String, String), (FileStat, u32)>,
}

pub struct FolderWatchService {
    shared: Arc<Mutex<Shared>>,
    /// Whether the worker should actively scan+process — true whenever *any* rule
    /// is enabled. Recomputed on every rule mutation.
    active: Arc<AtomicBool>,
    /// Set once at shutdown so the worker loop exits.
    stop: Arc<AtomicBool>,
    /// The file currently being transcribed: its owning rule id and a cancel
    /// token. Lets a rule-scoped disable/delete abort only its own in-flight file.
    current: Arc<Mutex<Option<(String, CancelToken)>>>,
}

impl FolderWatchService {
    /// Build the service, hydrate rules + processed-set from disk, and spawn the
    /// worker thread. The worker idles until a rule is enabled, so construction is
    /// cheap even when the feature is unused.
    pub fn new(
        store: Arc<SessionStore>,
        sink: Arc<dyn EventSink>,
        models: Arc<ModelService>,
        settings: Arc<SettingsService>,
        recording_active: Arc<AtomicBool>,
        file_transcription: Arc<FileTranscriptionService>,
    ) -> Arc<Self> {
        let rules = settings.get().folder_watch_rules;
        let active = Arc::new(AtomicBool::new(rules.iter().any(|r| r.enabled)));

        let mut processed = ProcessedState::load();
        // Reassign any single-watcher-era flat set to the migrated rule, then
        // flush the upgraded (nested) file once.
        if processed.legacy.is_some() {
            processed.migrate_legacy(&rules);
            processed.save();
        }

        let shared = Arc::new(Mutex::new(Shared {
            rules,
            entries: Vec::new(),
            processed,
            pending: HashMap::new(),
        }));

        let svc = Arc::new(Self {
            shared: Arc::clone(&shared),
            active: Arc::clone(&active),
            stop: Arc::new(AtomicBool::new(false)),
            current: Arc::new(Mutex::new(None)),
        });

        let worker = Worker {
            shared,
            active,
            stop: Arc::clone(&svc.stop),
            current: Arc::clone(&svc.current),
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

    /// The current watch state (rules + their logs), for initial UI hydration.
    /// Live changes to the activity logs arrive as
    /// [`SessionEvent::WatchEntryUpdate`].
    pub fn status(&self) -> FolderWatchDto {
        let shared = self.shared.lock().unwrap();
        let rules = shared
            .rules
            .iter()
            .map(|c| WatchRuleDto {
                id: c.id.clone(),
                name: c.name.clone(),
                input: c.input.clone(),
                output: c.output.clone(),
                format: c.format.clone(),
                enabled: c.enabled,
                entries: shared
                    .entries
                    .iter()
                    .filter(|e| e.rule_id == c.id)
                    .cloned()
                    .collect(),
            })
            .collect();
        FolderWatchDto { rules }
    }

    /// Create a rule watching `input → output`, starting enabled. Validates both
    /// folders exist and derives the name from the input basename.
    pub fn add_rule(
        &self,
        settings: &SettingsService,
        input: String,
        output: String,
        format: String,
    ) -> Result<WatchRuleDto, String> {
        validate_dirs(&input, &output)?;

        let config = FolderWatchConfig {
            id: new_watch_rule_id(),
            name: derive_watch_rule_name(&input),
            input,
            output,
            format,
            enabled: true,
        };
        settings.update(|s| s.folder_watch_rules.push(config.clone()))?;

        {
            let mut shared = self.shared.lock().unwrap();
            shared.rules.push(config.clone());
        }
        self.recompute_active();
        Ok(rule_dto(&config, &[]))
    }

    /// Rename a rule and/or repoint its folders/format. Renaming is always
    /// allowed; folder/format edits are **rejected while the rule is enabled**
    /// (stop it first — mirrors the single-watcher "stop to change" lock).
    pub fn update_rule(
        &self,
        settings: &SettingsService,
        id: String,
        name: Option<String>,
        input: Option<String>,
        output: Option<String>,
        format: Option<String>,
    ) -> Result<WatchRuleDto, String> {
        let folders_change = input.is_some() || output.is_some() || format.is_some();

        // Snapshot the current rule to validate against and to compute the result.
        let mut next = {
            let shared = self.shared.lock().unwrap();
            shared
                .rules
                .iter()
                .find(|r| r.id == id)
                .cloned()
                .ok_or_else(|| "That watch rule no longer exists.".to_string())?
        };

        if folders_change && next.enabled {
            return Err("Stop the rule before changing its folders.".to_string());
        }

        if let Some(n) = name {
            let trimmed = n.trim();
            next.name = if trimmed.is_empty() {
                derive_watch_rule_name(&next.input)
            } else {
                trimmed.to_string()
            };
        }
        if let Some(i) = input {
            next.input = i;
        }
        if let Some(o) = output {
            next.output = o;
        }
        if let Some(f) = format {
            next.format = f;
        }
        if folders_change {
            validate_dirs(&next.input, &next.output)?;
        }

        settings.update(|s| {
            if let Some(r) = s.folder_watch_rules.iter_mut().find(|r| r.id == id) {
                *r = next.clone();
            }
        })?;

        {
            let mut shared = self.shared.lock().unwrap();
            if let Some(r) = shared.rules.iter_mut().find(|r| r.id == id) {
                *r = next.clone();
            }
            if folders_change {
                // Folder/format change invalidates this rule's in-flight stability.
                shared.pending.retain(|(rid, _), _| rid != &id);
            }
        }
        Ok(self.rule_dto_by_id(&id).unwrap_or_else(|| rule_dto(&next, &[])))
    }

    /// Pause or resume a rule. Enabling validates its folders still exist.
    /// Disabling cancels the in-flight file only when it belongs to this rule.
    pub fn set_rule_enabled(
        &self,
        settings: &SettingsService,
        id: String,
        enabled: bool,
    ) -> Result<WatchRuleDto, String> {
        {
            let shared = self.shared.lock().unwrap();
            let rule = shared
                .rules
                .iter()
                .find(|r| r.id == id)
                .ok_or_else(|| "That watch rule no longer exists.".to_string())?;
            if enabled {
                validate_dirs(&rule.input, &rule.output)?;
            }
        }

        settings.update(|s| {
            if let Some(r) = s.folder_watch_rules.iter_mut().find(|r| r.id == id) {
                r.enabled = enabled;
            }
        })?;
        {
            let mut shared = self.shared.lock().unwrap();
            if let Some(r) = shared.rules.iter_mut().find(|r| r.id == id) {
                r.enabled = enabled;
            }
        }
        self.recompute_active();
        if !enabled {
            self.cancel_if_current_rule(&id);
        }
        self.rule_dto_by_id(&id)
            .ok_or_else(|| "That watch rule no longer exists.".to_string())
    }

    /// Delete a rule: stop it, drop its config, and purge its processed set,
    /// in-flight stability tracking, and activity log.
    pub fn delete_rule(&self, settings: &SettingsService, id: String) -> Result<(), String> {
        settings.update(|s| s.folder_watch_rules.retain(|r| r.id != id))?;
        {
            let mut shared = self.shared.lock().unwrap();
            shared.rules.retain(|r| r.id != id);
            shared.pending.retain(|(rid, _), _| rid != &id);
            shared.entries.retain(|e| e.rule_id != id);
            shared.processed.remove_rule(&id);
            shared.processed.save();
        }
        self.recompute_active();
        self.cancel_if_current_rule(&id);
        Ok(())
    }

    /// Stop the worker for good (window close). Aborts any in-flight file.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
        self.cancel_current();
    }

    // ── internals ──

    fn recompute_active(&self) {
        let any = self.shared.lock().unwrap().rules.iter().any(|r| r.enabled);
        self.active.store(any, Ordering::SeqCst);
    }

    fn rule_dto_by_id(&self, id: &str) -> Option<WatchRuleDto> {
        let shared = self.shared.lock().unwrap();
        let cfg = shared.rules.iter().find(|r| r.id == id)?;
        let entries: Vec<WatchEntryDto> =
            shared.entries.iter().filter(|e| e.rule_id == id).cloned().collect();
        Some(rule_dto(cfg, &entries))
    }

    fn cancel_current(&self) {
        if let Some((_, token)) = self.current.lock().unwrap().as_ref() {
            token.store(true, Ordering::SeqCst);
        }
    }

    /// Cancel the in-flight file only if it belongs to `rule_id`.
    fn cancel_if_current_rule(&self, rule_id: &str) {
        if let Some((rid, token)) = self.current.lock().unwrap().as_ref() {
            if rid == rule_id {
                token.store(true, Ordering::SeqCst);
            }
        }
    }
}

/// Validate that both folders are set and exist on disk.
fn validate_dirs(input: &str, output: &str) -> Result<(), String> {
    if input.is_empty() || output.is_empty() {
        return Err("Choose both an input and an output folder".to_string());
    }
    if !Path::new(input).is_dir() {
        return Err(format!("Input folder does not exist: {input}"));
    }
    if !Path::new(output).is_dir() {
        return Err(format!("Output folder does not exist: {output}"));
    }
    Ok(())
}

fn rule_dto(cfg: &FolderWatchConfig, entries: &[WatchEntryDto]) -> WatchRuleDto {
    WatchRuleDto {
        id: cfg.id.clone(),
        name: cfg.name.clone(),
        input: cfg.input.clone(),
        output: cfg.output.clone(),
        format: cfg.format.clone(),
        enabled: cfg.enabled,
        entries: entries.to_vec(),
    }
}

// ─── worker ──────────────────────────────────────────────────────────────────

/// Everything the background thread owns. Kept separate from the service handle
/// so the service's public methods don't accidentally touch worker-only state.
struct Worker {
    shared: Arc<Mutex<Shared>>,
    active: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    current: Arc<Mutex<Option<(String, CancelToken)>>>,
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
            if self.active.load(Ordering::Relaxed) {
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

    /// One scan across every enabled rule: find ready files and, if not busy,
    /// transcribe them one at a time.
    fn tick(&self) {
        let rules: Vec<FolderWatchConfig> = {
            let shared = self.shared.lock().unwrap();
            shared.rules.iter().filter(|r| r.enabled).cloned().collect()
        };
        if rules.is_empty() {
            return;
        }

        // Gather ready files across all rules, tagged with their owning rule.
        let mut ready: Vec<(FolderWatchConfig, PathBuf)> = Vec::new();
        for rule in &rules {
            let input = PathBuf::from(&rule.input);
            let output = PathBuf::from(&rule.output);
            if !input.is_dir() {
                continue;
            }
            // Recursively collect candidate media files, skipping the output tree
            // so generated transcripts (and any move/copy churn there) never feed
            // back in.
            let mut candidates = Vec::new();
            collect_media(&input, &output, &mut candidates);
            for path in self.advance_stability(&rule.id, &candidates) {
                ready.push((rule.clone(), path));
            }
        }
        if ready.is_empty() {
            return;
        }

        // Defer while a live recording or manual batch holds the engine; the ready
        // files stay ready (still in `pending` as stable) for the next tick.
        if self.recording_active.load(Ordering::Relaxed) || self.file_transcription.is_active() {
            return;
        }

        self.process_ready(ready);
    }

    /// Update per-rule, per-file stability counters against the current scan and
    /// return the files that are now ready (unchanged for [`STABLE_SCANS`] scans
    /// and not already processed *for this rule*).
    fn advance_stability(&self, rule_id: &str, candidates: &[PathBuf]) -> Vec<PathBuf> {
        let mut shared = self.shared.lock().unwrap();
        let mut ready = Vec::new();
        for path in candidates {
            let Some(stat) = FileStat::of(path) else { continue };
            let path_key = path.to_string_lossy().to_string();

            // Already transcribed at this exact identity for this rule → skip.
            if shared.processed.get(rule_id, &path_key) == Some(stat) {
                continue;
            }

            let entry = shared
                .pending
                .entry((rule_id.to_string(), path_key))
                .or_insert((stat, 0));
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

    /// Transcribe each ready file sequentially, mirroring its path into its
    /// rule's output tree. Rechecks the stop/busy gates and the owning rule's
    /// enabled flag between files so a disable, delete, or shutdown mid-run stops
    /// promptly.
    fn process_ready(&self, ready: Vec<(FolderWatchConfig, PathBuf)>) {
        let settings = self.settings.get();
        let transcriber =
            match make_file_transcriber(settings.transcription_engine, &self.models, &settings) {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("folder-watch: engine unavailable: {e}");
                    return;
                }
            };

        for (rule, path) in ready {
            if self.stop.load(Ordering::Relaxed)
                || self.recording_active.load(Ordering::Relaxed)
                || self.file_transcription.is_active()
                || !self.rule_enabled(&rule.id)
            {
                return;
            }

            let format = match rule.format.as_str() {
                "md" => crate::session::Format::Md,
                _ => crate::session::Format::Txt,
            };
            let input = Path::new(&rule.input);
            let output = Path::new(&rule.output);
            let out_path = mirrored_output(input, output, &path, format_ext(format));
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();

            let cancel: CancelToken = Arc::new(AtomicBool::new(false));
            *self.current.lock().unwrap() = Some((rule.id.clone(), Arc::clone(&cancel)));
            self.emit(&rule.id, &path, &name, "running", Some(0.0), None, None);

            let mut on_progress = |p: f32| {
                self.emit(&rule.id, &path, &name, "running", Some(p), None, None);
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
            *self.current.lock().unwrap() = None;

            match outcome {
                TranscribeOutcome::Done(written) => {
                    self.mark_processed(&rule.id, &path);
                    self.emit(
                        &rule.id,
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
                    self.mark_processed(&rule.id, &path);
                    self.emit(&rule.id, &path, &name, "failed", None, None, Some(message));
                }
                TranscribeOutcome::Cancelled => {
                    // Leave it out of the processed set so it's retried once the
                    // rule is re-enabled; drop the log entry.
                    self.remove_entry(&rule.id, &path);
                    return;
                }
            }
        }
    }

    fn rule_enabled(&self, rule_id: &str) -> bool {
        self.shared
            .lock()
            .unwrap()
            .rules
            .iter()
            .any(|r| r.id == rule_id && r.enabled)
    }

    /// Record a source path's current identity in the persisted processed-set for
    /// its rule, clear its stability tracking, and flush to disk.
    fn mark_processed(&self, rule_id: &str, path: &Path) {
        let Some(stat) = FileStat::of(path) else { return };
        let path_key = path.to_string_lossy().to_string();
        let mut shared = self.shared.lock().unwrap();
        shared.pending.remove(&(rule_id.to_string(), path_key.clone()));
        shared.processed.insert(rule_id, path_key, stat);
        shared.processed.save();
    }

    /// Upsert an activity-log entry (by rule + path) to the front of the log and
    /// emit it.
    fn emit(
        &self,
        rule_id: &str,
        path: &Path,
        name: &str,
        status: &str,
        progress: Option<f32>,
        output: Option<String>,
        error: Option<String>,
    ) {
        let path_str = path.to_string_lossy().to_string();
        let dto = WatchEntryDto {
            rule_id: rule_id.to_string(),
            path: path_str.clone(),
            name: name.to_string(),
            status: status.to_string(),
            progress,
            output,
            error,
        };
        {
            let mut shared = self.shared.lock().unwrap();
            shared.entries.retain(|e| !(e.rule_id == rule_id && e.path == path_str));
            shared.entries.insert(0, dto.clone());
            shared.entries.truncate(MAX_LOG_ENTRIES);
        }
        self.sink.emit_session(&SessionEvent::WatchEntryUpdate { entry: dto });
    }

    fn remove_entry(&self, rule_id: &str, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        self.shared
            .lock()
            .unwrap()
            .entries
            .retain(|e| !(e.rule_id == rule_id && e.path == path_str));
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

    fn stat(size: u64) -> FileStat {
        FileStat { size, mtime: 100 }
    }

    fn cfg(id: &str, input: &str, output: &str) -> FolderWatchConfig {
        FolderWatchConfig {
            id: id.to_string(),
            name: derive_watch_rule_name(input),
            input: input.to_string(),
            output: output.to_string(),
            format: "txt".to_string(),
            enabled: true,
        }
    }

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

    #[test]
    fn processed_set_is_isolated_per_rule() {
        // The same source path recorded under one rule must not mark it processed
        // for another — so the same filename under two rules both transcribe.
        let mut p = ProcessedState::default();
        p.insert("r1", "/in/a.wav".to_string(), stat(10));

        assert_eq!(p.get("r1", "/in/a.wav"), Some(stat(10)));
        assert_eq!(p.get("r2", "/in/a.wav"), None, "other rule is unaffected");

        p.remove_rule("r1");
        assert_eq!(p.get("r1", "/in/a.wav"), None, "delete purges the rule's set");
    }

    #[test]
    fn migrate_legacy_reassigns_flat_set_by_input_prefix() {
        // A single-watcher-era flat set: bare paths, no rule ids.
        let mut legacy = HashMap::new();
        legacy.insert("/in/a.wav".to_string(), stat(1));
        legacy.insert("/in/sub/b.mp3".to_string(), stat(2));
        legacy.insert("/elsewhere/c.wav".to_string(), stat(3));

        let mut p = ProcessedState { processed: HashMap::new(), legacy: Some(legacy) };
        let rules = vec![cfg("r1", "/in", "/out")];
        p.migrate_legacy(&rules);

        // Paths under the rule's input are reassigned to it…
        assert_eq!(p.get("r1", "/in/a.wav"), Some(stat(1)));
        assert_eq!(p.get("r1", "/in/sub/b.mp3"), Some(stat(2)));
        // …paths under no current rule are dropped.
        assert_eq!(p.get("r1", "/elsewhere/c.wav"), None);
        assert!(p.legacy.is_none(), "legacy set is consumed");
    }
}
