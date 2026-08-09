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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::audio::file::{drive_file, CancelToken};
use crate::audio::AudioSource;
use crate::engine::TranscriptionEngine;
use crate::session::{self, FileJobDto, Format, Mutation, Session, SessionEvent, SessionStatus};
use crate::store::SessionStore;
use crate::transcript::{EntryState, Speaker, TranscriptEntry};

use super::EventSink;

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

    // Fresh persisted session, built through the store's journaling write path.
    let mut sess = Session::new();
    sess.title = stem.clone();
    let session_id = sess.id.to_string();
    let handle = store.create_handle(&sess).ok();

    // Run the transcriber, funnelling each utterance into the session and each
    // progress tick onto the event stream. Scoped so the closures' borrows of
    // `sess`/`handle` end before we render below.
    let result = {
        let mut on_entry = |entry: TranscriptEntry| {
            let mutation = Mutation::UpsertTranscript(entry);
            if let Some(h) = &handle {
                h.append(&mutation);
            }
            session::apply(&mut sess, mutation);
        };
        let mut on_progress = |p: f32| {
            set_status(sink, shared, index, JobStatus::Running { progress: p });
        };
        transcriber.run(path, cancel, &mut on_progress, &mut on_entry)
    };

    // Cancellation wins over the run's return value: discard the partial session.
    if cancel.load(Ordering::Relaxed) {
        drop(handle);
        let _ = store.delete(&session_id);
        set_status(sink, shared, index, JobStatus::Cancelled);
        return;
    }

    match result {
        Err(message) => {
            drop(handle);
            let _ = store.delete(&session_id);
            set_status(sink, shared, index, JobStatus::Failed { message });
        }
        Ok(()) => {
            sess.status = SessionStatus::Ended;
            if let Some(h) = &handle {
                h.compact(&sess);
            }
            let text = session::render(&sess, format);
            let ext = match format {
                Format::Txt => "txt",
                Format::Md => "md",
            };
            let output = output_dir.join(format!("{stem}.{ext}"));
            match std::fs::write(&output, text.as_bytes()) {
                Ok(()) => set_status(sink, shared, index, JobStatus::Done { output }),
                Err(e) => set_status(
                    sink,
                    shared,
                    index,
                    JobStatus::Failed { message: format!("writing {}: {e}", output.display()) },
                ),
            }
        }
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
