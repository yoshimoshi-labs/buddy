//! Offline (file-upload) transcription as a batch queue.
//!
//! Unlike [`RecordingService`](super::RecordingService) — whose dedicated thread
//! exists only to host the `!Send` cpal stream — nothing here is `!Send`, so this
//! service keeps its queue in shared state and spawns one worker thread per batch.
//! That worker processes files sequentially (§9) while the service's own methods
//! (`cancel_file`, `cancel_batch`, `status`) stay responsive on the caller's
//! thread — cancellation has to interrupt a long-running batch, which a single
//! command-serialising thread could not do.
//!
//! Each file becomes its own persisted [`Session`] (created through the same
//! [`SessionStore`] journaling write path the live recorder uses), is rendered to
//! `output_dir/<stem>.<ext>` on success, and is discarded (session deleted, no
//! export) on cancellation. Failures are isolated to a single file (§14): the
//! batch never aborts. Live UI updates ride the existing `session-event` stream as
//! [`SessionEvent::FileJobUpdate`] / [`SessionEvent::FileBatchDone`].

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use uuid::Uuid;

use crate::audio::file::{drive_file, CancelToken};
use crate::audio::AudioSource;
use crate::engine::TranscriptionEngine;
use crate::session::{self, FileJobDto, Format, Mutation, Session, SessionEvent, SessionStatus};
use crate::settings::{EngineChoice, Settings};
use crate::store::SessionStore;
use crate::transcript::{EntryState, Speaker, TranscriptEntry};

use super::{EventSink, ModelService};

/// Minimum macOS major version for the native Apple `SpeechAnalyzer` engine.
const APPLE_ENGINE_MIN_MACOS: u32 = 26;

/// Name of the one-shot Swift helper that runs `SpeechAnalyzer` over a file.
const SPEECH_HELPER: &str = "buddy-speech-helper";

/// The segmenter's fixed working rate; `start_sample` offsets are in these units.
const SAMPLE_RATE: u64 = 16_000;

// ─── queue state ─────────────────────────────────────────────────────────────

/// Lifecycle of one queued file. `Running` carries fractional progress in
/// `[0.0, 1.0]`; the terminal states carry their result.
#[derive(Debug, Clone)]
pub enum JobStatus {
    Queued,
    Running { progress: f32 },
    Done { output: PathBuf },
    Failed { message: String },
    Cancelled,
}

/// One row of the batch queue. `cancel` is flipped to request that this file
/// stop (between frames while running, or before it starts while queued).
struct FileJob {
    path: PathBuf,
    status: JobStatus,
    cancel: CancelToken,
}

impl FileJob {
    fn to_dto(&self, index: usize) -> FileJobDto {
        let name = self
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let (status, progress, output, error) = match &self.status {
            JobStatus::Queued => ("queued", None, None, None),
            JobStatus::Running { progress } => ("running", Some(*progress), None, None),
            JobStatus::Done { output } => {
                ("done", None, Some(output.to_string_lossy().to_string()), None)
            }
            JobStatus::Failed { message } => ("failed", None, None, Some(message.clone())),
            JobStatus::Cancelled => ("cancelled", None, None, None),
        };
        FileJobDto {
            index,
            path: self.path.to_string_lossy().to_string(),
            name,
            status: status.to_string(),
            progress,
            output,
            error,
        }
    }
}

// ─── transcriber abstraction ─────────────────────────────────────────────────

/// Decodes, segments, and transcribes one file. Abstracted so the batch worker
/// can be unit-tested with a mock in place of the real Whisper + VAD pipeline.
pub trait FileTranscriber: Send + Sync + 'static {
    /// Transcribe `path`, invoking `on_entry` once per confirmed utterance in
    /// order and `on_progress` with fractional progress in `[0.0, 1.0]`.
    ///
    /// Must poll `cancel` and return early (`Ok`) when it is set — the caller
    /// discards the partial session. Returns `Err` on decode/transcribe failure,
    /// which fails just this file (§14).
    fn run(
        &self,
        path: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(f32),
        on_entry: &mut dyn FnMut(TranscriptEntry),
    ) -> Result<(), String>;
}

/// Production transcriber: the confirmed Whisper engine (§6) driven by the same
/// Silero VAD + segmenter as the live pipeline, over [`drive_file`].
///
/// Owns its engine outright (rather than sharing a slot) so the model is freed
/// as soon as the batch worker drops this transcriber — a model only stays
/// resident while a batch is running.
pub struct WhisperFileTranscriber {
    engine: Mutex<Box<dyn TranscriptionEngine>>,
    speech_threshold: f32,
    silence_endpoint_ms: u32,
}

impl WhisperFileTranscriber {
    pub fn new(
        engine: Box<dyn TranscriptionEngine>,
        speech_threshold: f32,
        silence_endpoint_ms: u32,
    ) -> Self {
        Self { engine: Mutex::new(engine), speech_threshold, silence_endpoint_ms }
    }
}

impl FileTranscriber for WhisperFileTranscriber {
    fn run(
        &self,
        path: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(f32),
        on_entry: &mut dyn FnMut(TranscriptEntry),
    ) -> Result<(), String> {
        // Phase 1 — decode + segment. `drive_file` uses an unbounded channel, so it
        // runs to completion here (fast relative to Whisper); we buffer the confirmed
        // utterances, then transcribe them in phase 2. Progress therefore tracks the
        // slow transcription pass, not the driver's sample offset.
        let (chunk_tx, chunk_rx) = std::sync::mpsc::channel();
        let vad = crate::audio::segmenter::build_silero_vad()
            .map_err(|e| format!("VAD init failed: {e}"))?;

        drive_file(
            path,
            AudioSource::Mic,
            vad,
            chunk_tx,
            cancel,
            |_progress| {}, // driver-level progress is phase 1 only; see above
            self.speech_threshold,
            self.silence_endpoint_ms,
        )
        .map_err(|e| format!("decoding {}: {e}", path.display()))?;

        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }

        // Phase 2 — transcribe the confirmed utterances only.
        use crate::audio::ChunkPass;
        let chunks: Vec<_> = chunk_rx
            .try_iter()
            .filter(|c| c.pass == ChunkPass::Confirmed)
            .collect();
        let total = chunks.len().max(1);

        for (i, chunk) in chunks.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            // Cancellable so a long utterance aborts mid-inference instead of
            // only being checked between utterances.
            let text = self
                .engine
                .lock()
                .unwrap()
                .transcribe_cancellable(&chunk.samples, SAMPLE_RATE as u32, cancel)
                .map_err(|e| format!("transcribing {}: {e}", path.display()))?;
            // A mid-inference abort returns whatever partial text it had; treat a
            // now-set flag as cancellation and stop before recording the entry.
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let source_offset_ms = chunk.start_sample.map(|s| s * 1000 / SAMPLE_RATE);
            on_entry(TranscriptEntry {
                utterance_id: chunk.utterance_id,
                speaker: Speaker::File,
                text,
                state: EntryState::Confirmed,
                timestamp: std::time::SystemTime::now(),
                source_offset_ms,
            });
            on_progress((i + 1) as f32 / total as f32);
        }
        Ok(())
    }
}

// ─── Apple engine ────────────────────────────────────────────────────────────

/// One line of the `buddy-speech-helper` stdout protocol. Tagged by `type`;
/// `end_ms` and the `meta`/`asset` events are additive — the minimum needed to
/// build an entry is `segment.start_ms` + `segment.text`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HelperMsg {
    /// Emitted once up front so the Rust side can turn `end_ms` into progress.
    Meta { duration_ms: u64 },
    /// Locale asset download progress (first run only). Currently informational.
    Asset {
        #[allow(dead_code)]
        state: String,
        #[serde(default)]
        progress: Option<f32>,
    },
    /// One final (non-volatile) recognized segment.
    Segment {
        start_ms: u64,
        #[serde(default)]
        end_ms: Option<u64>,
        text: String,
    },
    Done,
    Error { message: String },
}

/// Native on-device transcriber: a peer of [`WhisperFileTranscriber`] that
/// drives Apple's `SpeechAnalyzer` through the one-shot [`SPEECH_HELPER`] Swift
/// executable. `SpeechAnalyzer` decodes and segments audio itself, so — unlike
/// Whisper — there is no VAD/segmenter here; the helper streams one JSON line
/// per final segment and this type maps each to a [`TranscriptEntry`].
pub struct AppleFileTranscriber {
    binary: PathBuf,
    /// BCP-47 locale seed (from `settings.transcription_language`); the helper
    /// resolves the best-available region-qualified locale from it.
    locale: String,
}

impl AppleFileTranscriber {
    /// Fails fast (rather than spawning an unusable child) when the host is too
    /// old for `SpeechAnalyzer` or the helper binary isn't present.
    pub fn new(locale: String) -> Result<Self, String> {
        if !crate::platform::macos_at_least(APPLE_ENGINE_MIN_MACOS) {
            return Err(format!(
                "Apple transcription requires macOS {APPLE_ENGINE_MIN_MACOS} (Tahoe) or later"
            ));
        }
        let binary = crate::settings::find_helper_binary(SPEECH_HELPER)
            .map_err(|e| e.to_string())?;
        Ok(Self { binary, locale })
    }

    /// Test constructor: bind to an explicit helper binary (a fake script),
    /// bypassing OS gating and binary discovery.
    #[cfg(test)]
    fn with_binary(binary: PathBuf, locale: String) -> Self {
        Self { binary, locale }
    }
}

impl FileTranscriber for AppleFileTranscriber {
    fn run(
        &self,
        path: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(f32),
        on_entry: &mut dyn FnMut(TranscriptEntry),
    ) -> Result<(), String> {
        let mut child = Command::new(&self.binary)
            .arg("--file")
            .arg(path)
            .arg("--locale")
            .arg(&self.locale)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("spawning {SPEECH_HELPER}: {e}"))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{SPEECH_HELPER} produced no stdout"))?;
        let child = Arc::new(Mutex::new(child));

        // Cancellation kills the child promptly instead of waiting for the next
        // line to arrive — reading the pipe blocks, so a watcher thread polls the
        // flag and terminates the process out from under the read loop.
        let stop_watch = Arc::new(AtomicBool::new(false));
        let watcher = {
            let child = Arc::clone(&child);
            let cancel = Arc::clone(cancel);
            let stop = Arc::clone(&stop_watch);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = child.lock().unwrap().kill();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            })
        };

        let mut duration_ms: Option<u64> = None;
        let mut error: Option<String> = None;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break }; // pipe closed (likely killed)
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<HelperMsg>(&line) {
                Ok(HelperMsg::Meta { duration_ms: d }) => duration_ms = Some(d),
                Ok(HelperMsg::Asset { progress, .. }) => {
                    // First-run model download; surface as coarse pre-progress.
                    if let Some(p) = progress {
                        on_progress(p.clamp(0.0, 1.0));
                    }
                }
                Ok(HelperMsg::Segment { start_ms, end_ms, text }) => {
                    on_entry(TranscriptEntry {
                        utterance_id: Uuid::new_v4(),
                        speaker: Speaker::File,
                        text,
                        state: EntryState::Confirmed,
                        timestamp: std::time::SystemTime::now(),
                        source_offset_ms: Some(start_ms),
                    });
                    if let (Some(end), Some(total)) = (end_ms, duration_ms) {
                        if total > 0 {
                            on_progress((end as f32 / total as f32).clamp(0.0, 1.0));
                        }
                    }
                }
                Ok(HelperMsg::Done) => break,
                Ok(HelperMsg::Error { message }) => {
                    error = Some(message);
                    break;
                }
                Err(e) => log::warn!("{SPEECH_HELPER}: unparseable line: {e}: {line}"),
            }
        }

        stop_watch.store(true, Ordering::Relaxed);
        let _ = watcher.join();

        // Cancellation wins over any error/exit status: the batch worker discards
        // the partial session, so a clean early return is enough.
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(message) = error {
            let _ = child.lock().unwrap().wait();
            return Err(message);
        }
        let status = child
            .lock()
            .unwrap()
            .wait()
            .map_err(|e| format!("waiting on {SPEECH_HELPER}: {e}"))?;
        if !status.success() {
            return Err(format!("{SPEECH_HELPER} exited with {status}"));
        }
        Ok(())
    }
}

// ─── engine factory (the one place that names concrete engines) ──────────────

/// Build the file transcriber for the chosen engine. This is the *single*
/// strategy decision point: everything downstream is `dyn FileTranscriber`.
/// The confirmed Whisper engine is loaded lazily inside the `Whisper` arm only,
/// so the Apple path never touches [`ModelService`].
pub fn make_file_transcriber(
    choice: EngineChoice,
    models: &ModelService,
    settings: &Settings,
) -> Result<Arc<dyn FileTranscriber>, String> {
    Ok(match choice {
        EngineChoice::Whisper => {
            let confirmed = models.load_confirmed_engine()?;
            Arc::new(WhisperFileTranscriber::new(
                confirmed,
                settings.speech_threshold,
                settings.silence_endpoint_ms,
            ))
        }
        EngineChoice::Apple => Arc::new(AppleFileTranscriber::new(
            settings.transcription_language.clone(),
        )?),
    })
}

// ─── service ─────────────────────────────────────────────────────────────────

pub struct FileTranscriptionService {
    store: Arc<SessionStore>,
    sink: Arc<dyn EventSink>,
    jobs: Arc<Mutex<Vec<FileJob>>>,
    active: Arc<AtomicBool>,
}

impl FileTranscriptionService {
    pub fn new(store: Arc<SessionStore>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            store,
            sink,
            jobs: Arc::new(Mutex::new(Vec::new())),
            active: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Whether a batch is currently being processed. Used by the command layer to
    /// enforce mutual exclusion with live recording (§8).
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// The current queue, for initial UI hydration. Live changes arrive as events.
    pub fn status(&self) -> Vec<FileJobDto> {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, j)| j.to_dto(i))
            .collect()
    }

    /// Queue `files` and start processing them sequentially on a worker thread,
    /// returning the seeded queue so the caller can hydrate the UI without a
    /// second status pull. `transcriber` supplies the decode/transcribe
    /// implementation (real Whisper in production, a mock in tests). Fails if a
    /// batch is already running.
    pub fn start_batch(
        &self,
        files: Vec<PathBuf>,
        output_dir: PathBuf,
        format: Format,
        transcriber: Arc<dyn FileTranscriber>,
    ) -> Result<Vec<FileJobDto>, String> {
        // Claim the active flag atomically so two concurrent starts can't race.
        if self
            .active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("A file transcription batch is already running".to_string());
        }

        let jobs: Vec<FileJob> = files
            .into_iter()
            .map(|path| FileJob {
                path,
                status: JobStatus::Queued,
                cancel: Arc::new(AtomicBool::new(false)),
            })
            .collect();
        let dtos: Vec<FileJobDto> =
            jobs.iter().enumerate().map(|(i, j)| j.to_dto(i)).collect();
        *self.jobs.lock().unwrap() = jobs;

        let store = Arc::clone(&self.store);
        let sink = Arc::clone(&self.sink);
        let shared = Arc::clone(&self.jobs);
        let active = Arc::clone(&self.active);
        std::thread::Builder::new()
            .name("file-transcription-batch".into())
            .spawn(move || {
                process_batch(&store, &sink, &shared, output_dir, format, transcriber.as_ref());
                active.store(false, Ordering::SeqCst);
                sink.emit_session(&SessionEvent::FileBatchDone);
            })
            .map_err(|e| {
                self.active.store(false, Ordering::SeqCst);
                e.to_string()
            })?;
        Ok(dtos)
    }

    /// Request cancellation of a single queued or running file. The worker marks
    /// it `Cancelled` once it observes the flag.
    pub fn cancel_file(&self, index: usize) {
        if let Some(job) = self.jobs.lock().unwrap().get(index) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Request cancellation of the whole batch: the running file stops and every
    /// remaining queued file drains to `Cancelled`.
    pub fn cancel_batch(&self) {
        for job in self.jobs.lock().unwrap().iter() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

// ─── batch worker ────────────────────────────────────────────────────────────

/// Update a job's status under the lock and emit the change on the event stream.
fn set_status(
    sink: &Arc<dyn EventSink>,
    shared: &Arc<Mutex<Vec<FileJob>>>,
    index: usize,
    status: JobStatus,
) {
    let dto = {
        let mut jobs = shared.lock().unwrap();
        let Some(job) = jobs.get_mut(index) else { return };
        job.status = status;
        job.to_dto(index)
    };
    sink.emit_session(&SessionEvent::FileJobUpdate { job: dto });
}

/// Process every queued file in order. Each file is independent: a failure or
/// cancellation on one never stops the rest.
fn process_batch(
    store: &Arc<SessionStore>,
    sink: &Arc<dyn EventSink>,
    shared: &Arc<Mutex<Vec<FileJob>>>,
    output_dir: PathBuf,
    format: Format,
    transcriber: &dyn FileTranscriber,
) {
    let count = shared.lock().unwrap().len();
    for index in 0..count {
        let (path, cancel) = {
            let jobs = shared.lock().unwrap();
            (jobs[index].path.clone(), Arc::clone(&jobs[index].cancel))
        };

        // Cancelled while still queued: skip without doing any work.
        if cancel.load(Ordering::Relaxed) {
            set_status(sink, shared, index, JobStatus::Cancelled);
            continue;
        }
        set_status(sink, shared, index, JobStatus::Running { progress: 0.0 });

        process_file(store, sink, shared, index, &path, &cancel, format, &output_dir, transcriber);
    }
}

#[allow(clippy::too_many_arguments)]
fn process_file(
    store: &Arc<SessionStore>,
    sink: &Arc<dyn EventSink>,
    shared: &Arc<Mutex<Vec<FileJob>>>,
    index: usize,
    path: &Path,
    cancel: &CancelToken,
    format: Format,
    output_dir: &Path,
    transcriber: &dyn FileTranscriber,
) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "transcript".to_string());
    let output = output_dir.join(format!("{stem}.{}", format_ext(format)));

    let mut on_progress =
        |p: f32| set_status(sink, shared, index, JobStatus::Running { progress: p });
    let status = match transcribe_to_file(
        store,
        transcriber,
        path,
        &output,
        format,
        cancel,
        &mut on_progress,
    ) {
        TranscribeOutcome::Done(output) => JobStatus::Done { output },
        TranscribeOutcome::Cancelled => JobStatus::Cancelled,
        TranscribeOutcome::Failed(message) => JobStatus::Failed { message },
    };
    set_status(sink, shared, index, status);
}

/// The file extension for an export [`Format`].
pub fn format_ext(format: Format) -> &'static str {
    match format {
        Format::Txt => "txt",
        Format::Md => "md",
    }
}

/// Outcome of transcribing one file to disk via [`transcribe_to_file`].
pub enum TranscribeOutcome {
    /// Transcript rendered and written to this path.
    Done(PathBuf),
    /// Cancelled before completion; the partial session was discarded.
    Cancelled,
    /// Decode/transcribe/write failed; the partial session was discarded.
    Failed(String),
}

/// Transcribe one `path` into a fresh persisted [`Session`] and render it to
/// `output`, creating `output`'s parent directories if missing. Shared by the
/// batch worker and the folder watcher, so the "session per file → journal →
/// render → export" write path lives in exactly one place.
///
/// `on_progress` receives fractional progress in `[0.0, 1.0]`. On cancellation
/// or failure the partial session is deleted and no file is written — the
/// caller only has to map the returned [`TranscribeOutcome`] to its own UI state.
pub fn transcribe_to_file(
    store: &SessionStore,
    transcriber: &dyn FileTranscriber,
    path: &Path,
    output: &Path,
    format: Format,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(f32),
) -> TranscribeOutcome {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "transcript".to_string());

    // Fresh persisted session, built through the store's journaling write path.
    let mut sess = Session::new();
    sess.title = stem;
    let session_id = sess.id.to_string();
    let handle = store.create_handle(&sess).ok();

    // Run the transcriber, funnelling each utterance into the session. Scoped so
    // the closure's borrows of `sess`/`handle` end before we render below.
    let result = {
        let mut on_entry = |entry: TranscriptEntry| {
            let mutation = Mutation::UpsertTranscript(entry);
            if let Some(h) = &handle {
                h.append(&mutation);
            }
            session::apply(&mut sess, mutation);
        };
        transcriber.run(path, cancel, on_progress, &mut on_entry)
    };

    // Cancellation wins over the run's return value: discard the partial session.
    if cancel.load(Ordering::Relaxed) {
        drop(handle);
        let _ = store.delete(&session_id);
        return TranscribeOutcome::Cancelled;
    }

    if let Err(message) = result {
        drop(handle);
        let _ = store.delete(&session_id);
        return TranscribeOutcome::Failed(message);
    }

    sess.status = SessionStatus::Ended;
    if let Some(h) = &handle {
        h.compact(&sess);
    }
    let text = session::render(&sess, format);
    if let Some(parent) = output.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return TranscribeOutcome::Failed(format!(
                "creating {}: {e}",
                parent.display()
            ));
        }
    }
    match std::fs::write(output, text.as_bytes()) {
        Ok(()) => TranscribeOutcome::Done(output.to_path_buf()),
        Err(e) => TranscribeOutcome::Failed(format!("writing {}: {e}", output.display())),
    }
}

// ─── tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use uuid::Uuid;

    /// A fake sink that just counts/collects emitted events for assertions.
    struct FakeSink {
        events: Mutex<mpsc::Sender<SessionEvent>>,
    }
    impl EventSink for FakeSink {
        fn emit_json(&self, _event: &str, _payload: serde_json::Value) {}
        fn emit_session(&self, event: &SessionEvent) {
            let _ = self.events.lock().unwrap().send(event.clone());
        }
    }

    fn sink() -> (Arc<dyn EventSink>, mpsc::Receiver<SessionEvent>) {
        let (tx, rx) = mpsc::channel();
        (Arc::new(FakeSink { events: Mutex::new(tx) }), rx)
    }

    /// What a mock file should do, chosen per file by call order.
    #[derive(Clone)]
    enum Outcome {
        /// Emit these lines as confirmed entries, then succeed.
        Ok(Vec<String>),
        /// Fail this file.
        Fail(String),
        /// Spin until cancelled, then return early (simulates a long file).
        WaitForCancel,
    }

    struct MockTranscriber {
        outcomes: Vec<Outcome>,
        calls: std::sync::atomic::AtomicUsize,
    }
    impl MockTranscriber {
        fn new(outcomes: Vec<Outcome>) -> Arc<Self> {
            Arc::new(Self { outcomes, calls: std::sync::atomic::AtomicUsize::new(0) })
        }
    }
    impl FileTranscriber for MockTranscriber {
        fn run(
            &self,
            _path: &Path,
            cancel: &CancelToken,
            on_progress: &mut dyn FnMut(f32),
            on_entry: &mut dyn FnMut(TranscriptEntry),
        ) -> Result<(), String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            match self.outcomes.get(n).cloned().unwrap_or(Outcome::Ok(vec![])) {
                Outcome::Ok(lines) => {
                    let total = lines.len().max(1);
                    for (i, line) in lines.into_iter().enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        on_entry(TranscriptEntry {
                            utterance_id: Uuid::new_v4(),
                            speaker: Speaker::File,
                            text: line,
                            state: EntryState::Confirmed,
                            timestamp: std::time::SystemTime::now(),
                            source_offset_ms: Some((i as u64) * 1000),
                        });
                        on_progress((i + 1) as f32 / total as f32);
                    }
                    Ok(())
                }
                Outcome::Fail(msg) => Err(msg),
                Outcome::WaitForCancel => {
                    while !cancel.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Ok(())
                }
            }
        }
    }

    fn service(dir: &TempDir) -> (FileTranscriptionService, mpsc::Receiver<SessionEvent>) {
        let store = Arc::new(SessionStore::at(dir.path().join("sessions")));
        let (sink, rx) = sink();
        (FileTranscriptionService::new(store, sink), rx)
    }

    /// Poll until the batch goes idle (or time out).
    fn wait_idle(svc: &FileTranscriptionService) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while svc.is_active() {
            assert!(Instant::now() < deadline, "batch did not finish in time");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn statuses(svc: &FileTranscriptionService) -> Vec<String> {
        svc.status().into_iter().map(|j| j.status).collect()
    }

    #[test]
    fn batch_success_writes_outputs_and_goes_idle() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        let files = vec![out.join("a.wav"), out.join("b.wav")];
        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["hello".into()]),
            Outcome::Ok(vec!["world".into(), "again".into()]),
        ]);
        svc.start_batch(files, out.clone(), Format::Txt, mock).unwrap();
        wait_idle(&svc);

        assert_eq!(statuses(&svc), vec!["done", "done"]);
        let a = std::fs::read_to_string(out.join("a.txt")).unwrap();
        assert_eq!(a, "[0:00] hello\n");
        let b = std::fs::read_to_string(out.join("b.txt")).unwrap();
        assert_eq!(b, "[0:00] world\n[0:01] again\n");
    }

    #[test]
    fn failure_is_isolated_to_one_file() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        let files = vec![out.join("a.wav"), out.join("bad.wav"), out.join("c.wav")];
        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["ok one".into()]),
            Outcome::Fail("boom".into()),
            Outcome::Ok(vec!["ok three".into()]),
        ]);
        svc.start_batch(files, out.clone(), Format::Txt, mock).unwrap();
        wait_idle(&svc);

        assert_eq!(statuses(&svc), vec!["done", "failed", "done"]);
        // The failed file wrote no output; its session was discarded.
        assert!(!out.join("bad.txt").exists());
        assert!(out.join("a.txt").exists());
        assert!(out.join("c.txt").exists());
        let failed = &svc.status()[1];
        assert_eq!(failed.error.as_deref(), Some("boom"));
    }

    #[test]
    fn cancel_batch_drains_remaining_to_cancelled() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        // First file blocks until cancelled; the rest are still queued.
        let files = vec![out.join("a.wav"), out.join("b.wav"), out.join("c.wav")];
        let mock = MockTranscriber::new(vec![
            Outcome::WaitForCancel,
            Outcome::Ok(vec!["never".into()]),
            Outcome::Ok(vec!["never".into()]),
        ]);
        svc.start_batch(files, out.clone(), Format::Txt, mock).unwrap();

        // Wait until the first file is actually running before cancelling.
        let deadline = Instant::now() + Duration::from_secs(5);
        while svc.status().first().map(|j| j.status.clone()) != Some("running".to_string()) {
            assert!(Instant::now() < deadline, "first file never started");
            std::thread::sleep(Duration::from_millis(2));
        }
        svc.cancel_batch();
        wait_idle(&svc);

        assert_eq!(statuses(&svc), vec!["cancelled", "cancelled", "cancelled"]);
        // Nothing was exported.
        assert!(std::fs::read_dir(&out).unwrap().next().is_none());
    }

    #[test]
    fn cancel_single_queued_file_only() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        let files = vec![out.join("a.wav"), out.join("b.wav")];
        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["first".into()]),
            Outcome::Ok(vec!["second".into()]),
        ]);
        // Cancel the second file before starting; a blocking first file keeps the
        // batch alive long enough for the cancel to land while file 2 is queued.
        svc.cancel_file(999); // out of range is a no-op
        svc.start_batch(files, out.clone(), Format::Txt, mock).unwrap();
        svc.cancel_file(1);
        wait_idle(&svc);

        let final_statuses = statuses(&svc);
        assert_eq!(final_statuses[0], "done");
        assert_eq!(final_statuses[1], "cancelled");
        assert!(out.join("a.txt").exists());
        assert!(!out.join("b.txt").exists());
    }

    #[test]
    fn second_start_while_active_is_rejected() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        let mock = MockTranscriber::new(vec![Outcome::WaitForCancel]);
        svc.start_batch(vec![out.join("a.wav")], out.clone(), Format::Txt, mock)
            .unwrap();

        let mock2 = MockTranscriber::new(vec![Outcome::Ok(vec![])]);
        let err = svc
            .start_batch(vec![out.join("b.wav")], out.clone(), Format::Md, mock2)
            .unwrap_err();
        assert!(err.contains("already running"));

        svc.cancel_batch();
        wait_idle(&svc);
    }

    // ─── Apple transcriber (against a fake helper script) ────────────────────

    /// Write an executable shell script that emits `body` to stdout, and return
    /// its path. Mirrors the "fake helper" approach so no real Apple calls run.
    #[cfg(unix)]
    fn fake_helper(dir: &TempDir, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Drive `AppleFileTranscriber::run`, collecting entries and the last progress.
    fn run_apple(
        t: &AppleFileTranscriber,
        cancel: &CancelToken,
    ) -> (Result<(), String>, Vec<TranscriptEntry>, f32) {
        let entries = Arc::new(Mutex::new(Vec::new()));
        let last_progress = Arc::new(Mutex::new(0.0f32));
        let result = {
            let e = Arc::clone(&entries);
            let p = Arc::clone(&last_progress);
            let mut on_entry = move |entry: TranscriptEntry| e.lock().unwrap().push(entry);
            let mut on_progress = move |v: f32| *p.lock().unwrap() = v;
            t.run(Path::new("audio.wav"), cancel, &mut on_progress, &mut on_entry)
        };
        let entries = Arc::try_unwrap(entries).unwrap().into_inner().unwrap();
        let progress = *last_progress.lock().unwrap();
        (result, entries, progress)
    }

    #[test]
    #[cfg(unix)]
    fn apple_maps_segments_to_entries() {
        let dir = TempDir::new().unwrap();
        let helper = fake_helper(
            &dir,
            "buddy-speech-helper",
            r#"#!/bin/sh
echo '{"type":"meta","duration_ms":4000}'
echo '{"type":"segment","start_ms":0,"end_ms":2000,"text":"hello"}'
echo '{"type":"segment","start_ms":2000,"end_ms":4000,"text":"world"}'
echo '{"type":"done"}'
"#,
        );
        let t = AppleFileTranscriber::with_binary(helper, "en".into());
        let cancel: CancelToken = Arc::new(AtomicBool::new(false));
        let (result, entries, progress) = run_apple(&t, &cancel);

        assert!(result.is_ok(), "run failed: {result:?}");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "hello");
        assert_eq!(entries[0].source_offset_ms, Some(0));
        assert_eq!(entries[0].speaker, Speaker::File);
        assert_eq!(entries[0].state, EntryState::Confirmed);
        assert_eq!(entries[1].text, "world");
        assert_eq!(entries[1].source_offset_ms, Some(2000));
        assert!((progress - 1.0).abs() < 1e-6, "final progress was {progress}");
    }

    #[test]
    #[cfg(unix)]
    fn apple_error_line_fails_the_file() {
        let dir = TempDir::new().unwrap();
        let helper = fake_helper(
            &dir,
            "buddy-speech-helper",
            r#"#!/bin/sh
echo '{"type":"error","message":"model unavailable"}'
exit 1
"#,
        );
        let t = AppleFileTranscriber::with_binary(helper, "en".into());
        let cancel: CancelToken = Arc::new(AtomicBool::new(false));
        let (result, entries, _) = run_apple(&t, &cancel);

        assert_eq!(result.unwrap_err(), "model unavailable");
        assert!(entries.is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn apple_cancel_kills_child_and_returns_ok() {
        let dir = TempDir::new().unwrap();
        // Emits one segment, then blocks forever without a `done`.
        let helper = fake_helper(
            &dir,
            "buddy-speech-helper",
            r#"#!/bin/sh
echo '{"type":"meta","duration_ms":10000}'
echo '{"type":"segment","start_ms":0,"end_ms":1000,"text":"partial"}'
sleep 30
"#,
        );
        let t = Arc::new(AppleFileTranscriber::with_binary(helper, "en".into()));
        let cancel: CancelToken = Arc::new(AtomicBool::new(false));

        let handle = {
            let t = Arc::clone(&t);
            let cancel = Arc::clone(&cancel);
            std::thread::spawn(move || run_apple(&t, &cancel))
        };

        std::thread::sleep(Duration::from_millis(200));
        cancel.store(true, Ordering::Relaxed);

        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() {
            assert!(Instant::now() < deadline, "cancel did not stop the child");
            std::thread::sleep(Duration::from_millis(10));
        }
        let (result, _, _) = handle.join().unwrap();
        assert!(result.is_ok(), "cancelled run should return Ok, got {result:?}");
    }

    #[test]
    fn emits_job_updates_and_batch_done() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, rx) = service(&dir);

        let mock = MockTranscriber::new(vec![Outcome::Ok(vec!["a".into()])]);
        svc.start_batch(vec![out.join("a.wav")], out.clone(), Format::Txt, mock)
            .unwrap();
        wait_idle(&svc);

        let events: Vec<SessionEvent> = rx.try_iter().collect();
        assert!(events
            .iter()
            .any(|e| matches!(e, SessionEvent::FileJobUpdate { .. })));
        assert!(events
            .iter()
            .any(|e| matches!(e, SessionEvent::FileBatchDone)));
    }
}
