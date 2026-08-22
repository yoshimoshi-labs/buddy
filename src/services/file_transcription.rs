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

/// Which pass a running file is in, surfaced so the UI can say what's actually
/// happening instead of a bare "running" that sits at 0% during the slow early
/// steps. Whisper loads its model, runs a fast VAD segmentation pass, then the
/// slow transcription pass; Apple reports a one-off model-download step on first
/// run before transcribing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStage {
    /// Loading the engine (Whisper model → Metal) or downloading a first-run
    /// asset (Apple). Progress here is coarse or absent.
    Loading,
    /// Decoding + VAD segmentation — Whisper's phase 1, over the whole file.
    Segmenting,
    /// Engine inference over the segmented utterances.
    Transcribing,
}

impl FileStage {
    /// The wire tag the frontend keys on (see `FileJobDto.stage`).
    fn as_str(self) -> &'static str {
        match self {
            FileStage::Loading => "loading",
            FileStage::Segmenting => "segmenting",
            FileStage::Transcribing => "transcribing",
        }
    }
}

/// Lifecycle of one queued file. `Running` carries the current [`FileStage`] and
/// that stage's fractional progress in `[0.0, 1.0]`; the terminal states carry
/// their result.
#[derive(Debug, Clone)]
pub enum JobStatus {
    Queued,
    Running { stage: FileStage, progress: f32 },
    Done { output: PathBuf },
    Failed { message: String },
    Cancelled,
}

/// One unit of work handed to [`FileTranscriptionService::start_batch`]: decode
/// `input` and write the rendered transcript to `output` (full path, extension
/// included). The caller decides the destination layout — flat for hand-picked
/// files, mirrored under an output tree for files expanded from a folder — so the
/// queue itself stays layout-agnostic.
pub struct BatchItem {
    pub input: PathBuf,
    pub output: PathBuf,
}

/// One row of the queue. Carries its own precomputed `output`/`format` so files
/// added in a later call can target a different destination than earlier ones.
/// `cancel` is flipped to request that this file stop (between frames while
/// running, or before it starts while queued).
struct FileJob {
    path: PathBuf,
    output: PathBuf,
    format: Format,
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
        let (status, stage, progress, output, error) = match &self.status {
            JobStatus::Queued => ("queued", None, None, None, None),
            JobStatus::Running { stage, progress } => {
                ("running", Some(stage.as_str()), Some(*progress), None, None)
            }
            JobStatus::Done { output } => {
                ("done", None, None, Some(output.to_string_lossy().to_string()), None)
            }
            JobStatus::Failed { message } => ("failed", None, None, None, Some(message.clone())),
            JobStatus::Cancelled => ("cancelled", None, None, None, None),
        };
        FileJobDto {
            index,
            path: self.path.to_string_lossy().to_string(),
            name,
            status: status.to_string(),
            stage: stage.map(str::to_string),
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
    /// order and `on_progress` with the current [`FileStage`] and that stage's
    /// fractional progress in `[0.0, 1.0]`.
    ///
    /// Must poll `cancel` and return early (`Ok`) when it is set — the caller
    /// discards the partial session. Returns `Err` on decode/transcribe failure,
    /// which fails just this file (§14).
    fn run(
        &self,
        path: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(FileStage, f32),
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
        on_progress: &mut dyn FnMut(FileStage, f32),
        on_entry: &mut dyn FnMut(TranscriptEntry),
    ) -> Result<(), String> {
        // Phase 1 — decode + segment. `drive_file` uses an unbounded channel, so it
        // runs to completion here (fast relative to Whisper); we buffer the confirmed
        // utterances, then transcribe them in phase 2. Progress therefore tracks the
        // slow transcription pass, not the driver's sample offset.
        let (chunk_tx, chunk_rx) = std::sync::mpsc::channel();
        log::debug!("whisper file: building Silero VAD for {}", path.display());
        let vad = crate::audio::segmenter::build_silero_vad()
            .map_err(|e| format!("VAD init failed: {e}"))?;

        log::debug!("whisper file: decoding + segmenting {}", path.display());
        // Announce Segmenting before the (event-less) decode so the UI shows the
        // right stage during it, rather than sitting on the prior Loading label —
        // `drive_file`'s own progress doesn't fire until decode finishes.
        on_progress(FileStage::Segmenting, 0.0);
        // Driver progress covers phase 1 (decode + VAD segmentation); phase 2 below
        // reports the slow transcription pass. Surfacing both as distinct stages is
        // what lets the UI show "Segmenting…" moving instead of sitting at 0% until
        // the first utterance transcribes.
        let mut last_logged = 0.0f32;
        drive_file(
            path,
            AudioSource::Mic,
            vad,
            chunk_tx,
            cancel,
            |progress| {
                if progress - last_logged >= 0.1 || progress >= 1.0 {
                    last_logged = progress;
                    log::debug!("whisper file: segmenting {:.0}%", progress * 100.0);
                }
                on_progress(FileStage::Segmenting, progress);
            },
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
        log::debug!(
            "whisper file: {} segmented into {} confirmed utterance(s)",
            path.display(),
            chunks.len()
        );

        for (i, chunk) in chunks.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            log::debug!(
                "whisper file: transcribing utterance {}/{total} ({} samples)",
                i + 1,
                chunk.samples.len()
            );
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
            on_progress(FileStage::Transcribing, (i + 1) as f32 / total as f32);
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
        on_progress: &mut dyn FnMut(FileStage, f32),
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
                    // First-run model download; surface as the Loading stage.
                    if let Some(p) = progress {
                        on_progress(FileStage::Loading, p.clamp(0.0, 1.0));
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
                            on_progress(FileStage::Transcribing, (end as f32 / total as f32).clamp(0.0, 1.0));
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

/// Builds a fresh [`FileTranscriber`] (with its own owned engine) for one worker.
/// Deferred rather than a ready value because each pool worker needs its *own*
/// engine — sharing one behind a lock would serialise inference and defeat the
/// point of raising the concurrency — and because building it (loading Whisper)
/// is slow, so it runs on the worker thread, not the enqueueing command.
pub type TranscriberFactory =
    Arc<dyn Fn() -> Result<Arc<dyn FileTranscriber>, String> + Send + Sync>;

/// Everything the worker pool touches, behind one `Arc` so every worker shares it.
struct Inner {
    store: Arc<SessionStore>,
    sink: Arc<dyn EventSink>,
    state: Mutex<QueueState>,
}

/// The queue and the live-worker count under one lock, so claiming a job and a
/// worker deciding to exit are atomic with respect to a concurrent enqueue —
/// that ordering is what stops a just-added file from being orphaned by the last
/// worker exiting, or `FileBatchDone` firing while work remains.
struct QueueState {
    /// Every file ever queued this session, terminal rows included, addressed by
    /// vec index (that index is the `FileJobDto.index` the frontend keys on).
    jobs: Vec<FileJob>,
    /// Number of live worker threads. Only ever changed under this lock.
    workers: usize,
}

impl Inner {
    /// Update a job's status under the lock and emit the change on the event stream.
    fn set_status(&self, index: usize, status: JobStatus) {
        let dto = {
            let mut st = self.state.lock().unwrap();
            let Some(job) = st.jobs.get_mut(index) else { return };
            job.status = status;
            job.to_dto(index)
        };
        self.sink.emit_session(&SessionEvent::FileJobUpdate { job: dto });
    }
}

pub struct FileTranscriptionService {
    inner: Arc<Inner>,
}

impl FileTranscriptionService {
    pub fn new(store: Arc<SessionStore>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                sink,
                state: Mutex::new(QueueState { jobs: Vec::new(), workers: 0 }),
            }),
        }
    }

    /// Whether any file is still queued or being transcribed. Used by the command
    /// layer to enforce mutual exclusion with live recording (§8).
    pub fn is_active(&self) -> bool {
        let st = self.inner.state.lock().unwrap();
        st.workers > 0
            || st
                .jobs
                .iter()
                .any(|j| matches!(j.status, JobStatus::Queued | JobStatus::Running { .. }))
    }

    /// The current queue, for initial UI hydration. Live changes arrive as events.
    pub fn status(&self) -> Vec<FileJobDto> {
        self.inner
            .state
            .lock()
            .unwrap()
            .jobs
            .iter()
            .enumerate()
            .map(|(i, j)| j.to_dto(i))
            .collect()
    }

    /// Append `files` to the rolling queue and make sure the worker pool is
    /// running, returning the whole queue so the caller can hydrate the UI without
    /// a second status pull. Files can be added at any time — including while a
    /// batch is already in flight; they queue behind whatever is running.
    ///
    /// The pool runs up to `max_concurrent` files at once (clamped to ≥1); each
    /// worker builds its own transcriber from `factory`. Every item carries its
    /// own precomputed `output`, so one call can mix flat and mirrored
    /// destinations and a later add can target a different folder.
    pub fn start_batch(
        &self,
        items: Vec<BatchItem>,
        format: Format,
        max_concurrent: usize,
        factory: TranscriberFactory,
    ) -> Result<Vec<FileJobDto>, String> {
        let max_concurrent = max_concurrent.max(1);

        // Append the new rows and reserve the workers we need — both under the one
        // lock, so the reservation can't race a worker exiting (see `QueueState`).
        let (dtos, to_spawn) = {
            let mut st = self.inner.state.lock().unwrap();
            for item in items {
                st.jobs.push(FileJob {
                    path: item.input,
                    output: item.output,
                    format,
                    status: JobStatus::Queued,
                    cancel: Arc::new(AtomicBool::new(false)),
                });
            }
            let pending = st
                .jobs
                .iter()
                .filter(|j| matches!(j.status, JobStatus::Queued))
                .count();
            // Top the pool up to `max_concurrent`, but never spawn more workers
            // than there are files left to do.
            let to_spawn = max_concurrent.saturating_sub(st.workers).min(pending);
            st.workers += to_spawn;
            let dtos = st.jobs.iter().enumerate().map(|(i, j)| j.to_dto(i)).collect();
            (dtos, to_spawn)
        };

        let mut spawned = 0;
        for _ in 0..to_spawn {
            let inner = Arc::clone(&self.inner);
            let factory = Arc::clone(&factory);
            match std::thread::Builder::new()
                .name("file-transcription-worker".into())
                .spawn(move || run_worker(inner, factory))
            {
                Ok(_) => spawned += 1,
                Err(e) => {
                    // Release the reservations we made but couldn't fill.
                    self.inner.state.lock().unwrap().workers -= to_spawn - spawned;
                    return Err(e.to_string());
                }
            }
        }
        Ok(dtos)
    }

    /// Drop terminal rows from the queue once nothing is in flight, so the tray
    /// starts fresh on the next add. A no-op while a batch is active (clearing
    /// mid-run would renumber the indices live updates are keyed on).
    pub fn clear(&self) {
        let mut st = self.inner.state.lock().unwrap();
        if st.workers == 0 {
            st.jobs.clear();
        }
    }

    /// Request cancellation of a single queued or running file. The worker marks
    /// it `Cancelled` once it observes the flag.
    pub fn cancel_file(&self, index: usize) {
        if let Some(job) = self.inner.state.lock().unwrap().jobs.get(index) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Request cancellation of everything queued or running: each running file
    /// stops and every remaining queued file drains to `Cancelled`.
    pub fn cancel_batch(&self) {
        for job in self.inner.state.lock().unwrap().jobs.iter() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

// ─── worker pool ─────────────────────────────────────────────────────────────

/// What a worker got when it reached under the lock for its next unit of work.
enum Claim {
    /// A queued file, now marked `Running`; `dto` is the update to emit.
    Job {
        index: usize,
        path: PathBuf,
        output: PathBuf,
        format: Format,
        cancel: CancelToken,
        dto: FileJobDto,
    },
    /// A queued file already flagged for cancellation, now marked `Cancelled`.
    Cancelled(FileJobDto),
    /// No pending work; this worker is retiring. `last` is set for the final one.
    Empty { last: bool },
}

/// One pool worker: pull the next queued file and process it until the queue
/// drains, then retire. Builds its own transcriber (engine) lazily on the first
/// file and reuses it for the rest; dropping it on retirement frees the model.
fn run_worker(inner: Arc<Inner>, factory: TranscriberFactory) {
    let mut transcriber: Option<Arc<dyn FileTranscriber>> = None;
    loop {
        let claim = {
            let mut st = inner.state.lock().unwrap();
            match st.jobs.iter().position(|j| matches!(j.status, JobStatus::Queued)) {
                Some(i) => {
                    let job = &mut st.jobs[i];
                    let cancel = Arc::clone(&job.cancel);
                    if cancel.load(Ordering::Relaxed) {
                        job.status = JobStatus::Cancelled;
                        Claim::Cancelled(job.to_dto(i))
                    } else {
                        // Starts in Loading: the next thing the worker does is build
                        // the engine (a slow Whisper/Metal load on the first file);
                        // the transcriber then reports Segmenting/Transcribing itself.
                        job.status = JobStatus::Running { stage: FileStage::Loading, progress: 0.0 };
                        Claim::Job {
                            index: i,
                            path: job.path.clone(),
                            output: job.output.clone(),
                            format: job.format,
                            cancel,
                            dto: job.to_dto(i),
                        }
                    }
                }
                None => {
                    st.workers -= 1;
                    Claim::Empty { last: st.workers == 0 }
                }
            }
        };

        match claim {
            Claim::Empty { last } => {
                if last {
                    log::info!("file transcription: queue drained, batch complete");
                    inner.sink.emit_session(&SessionEvent::FileBatchDone);
                } else {
                    log::debug!("file transcription: worker retiring, no work left");
                }
                return;
            }
            Claim::Cancelled(dto) => {
                log::info!("file transcription: job {} cancelled while queued", dto.index);
                inner.sink.emit_session(&SessionEvent::FileJobUpdate { job: dto });
            }
            Claim::Job { index, path, output, format, cancel, dto } => {
                log::info!(
                    "file transcription: starting job {index} — {} -> {}",
                    path.display(),
                    output.display()
                );
                inner.sink.emit_session(&SessionEvent::FileJobUpdate { job: dto });

                // Build this worker's engine on its first file; reuse it after.
                if transcriber.is_none() {
                    log::info!("file transcription: loading engine for job {index}…");
                    match (factory)() {
                        Ok(t) => transcriber = Some(t),
                        Err(e) => {
                            log::error!("file transcription: engine load failed for job {index}: {e}");
                            inner.set_status(index, JobStatus::Failed { message: e });
                            continue;
                        }
                    }
                }
                let transcriber = transcriber.as_ref().unwrap().as_ref();

                let mut on_progress = |stage: FileStage, p: f32| {
                    log::debug!(
                        "file transcription: job {index} {} {:.0}%",
                        stage.as_str(),
                        p * 100.0
                    );
                    inner.set_status(index, JobStatus::Running { stage, progress: p });
                };
                // Catch a panic from deep in the engine (whisper-rs' C FFI, the VAD,
                // or a decoder) instead of letting it unwind the worker thread. Two
                // reasons: it keeps a single bad file's failure isolated to that file
                // (§14, same as an `Err`), and — critically — it lets the worker reach
                // its retirement `workers -= 1` below. A worker that unwound past that
                // point would leak its pool slot, so every later batch would compute
                // `to_spawn == 0` and its files would sit `queued` forever.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    transcribe_to_file(
                        &inner.store,
                        transcriber,
                        &path,
                        &output,
                        format,
                        &cancel,
                        &mut on_progress,
                    )
                }));
                let status = match outcome {
                    Ok(TranscribeOutcome::Done(output)) => {
                        log::info!("file transcription: job {index} done -> {}", output.display());
                        JobStatus::Done { output }
                    }
                    Ok(TranscribeOutcome::Cancelled) => {
                        log::info!("file transcription: job {index} cancelled mid-run");
                        JobStatus::Cancelled
                    }
                    Ok(TranscribeOutcome::Failed(message)) => {
                        log::error!("file transcription: job {index} failed: {message}");
                        JobStatus::Failed { message }
                    }
                    Err(panic) => {
                        let message = format!("transcription panicked: {}", panic_message(&*panic));
                        log::error!("file transcription: job {index} {message}");
                        JobStatus::Failed { message }
                    }
                };
                inner.set_status(index, status);
            }
        }
    }
}

/// Best-effort human-readable message from a caught panic payload. Panics carry
/// either a `&str` (`panic!("literal")`) or a `String` (`panic!("{x}")`); anything
/// else is opaque.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// The file extension for an export [`Format`].
pub fn format_ext(format: Format) -> &'static str {
    match format {
        Format::Txt => "txt",
        Format::Md => "md",
    }
}

// ─── media discovery (shared by the batch command and the folder watcher) ────

/// Default supported input media extensions (lower-cased comparison). The folder
/// watcher scans for all of these; the file-upload folder picker lets the user
/// narrow to a subset.
pub const MEDIA_EXTS: &[&str] = &["wav", "mp3", "m4a"];

/// Whether `path`'s extension is one of `exts` (case-insensitive).
pub fn is_media(path: &Path, exts: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Recursively collect files under `dir` whose extension is in `exts`, skipping
/// hidden entries and — when `skip` is `Some` — anything inside that tree (used
/// to keep a generated-output folder from feeding back in).
pub fn collect_media(dir: &Path, exts: &[&str], skip: Option<&Path>, out: &mut Vec<PathBuf>) {
    if skip == Some(dir) {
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
            collect_media(&path, exts, skip, out);
        } else if file_type.is_file() && is_media(&path, exts) {
            out.push(path);
        }
    }
}

/// Map an input `file` to its transcript path under `output`, preserving the
/// subfolder structure relative to `input`. Falls back to a flat filename if the
/// path isn't under `input`.
pub fn mirrored_output(input: &Path, output: &Path, file: &Path, ext: &str) -> PathBuf {
    let rel = file
        .strip_prefix(input)
        .unwrap_or_else(|_| Path::new(file.file_name().unwrap_or(file.as_os_str())));
    output.join(rel).with_extension(ext)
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
/// `on_progress` receives the current [`FileStage`] and that stage's fractional
/// progress in `[0.0, 1.0]`. On cancellation or failure the partial session is
/// deleted and no file is written — the caller only has to map the returned
/// [`TranscribeOutcome`] to its own UI state.
pub fn transcribe_to_file(
    store: &SessionStore,
    transcriber: &dyn FileTranscriber,
    path: &Path,
    output: &Path,
    format: Format,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(FileStage, f32),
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
        /// Panic while transcribing this file (simulates an engine/FFI panic).
        Panic(String),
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
            on_progress: &mut dyn FnMut(FileStage, f32),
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
                        on_progress(FileStage::Transcribing, (i + 1) as f32 / total as f32);
                    }
                    Ok(())
                }
                Outcome::Fail(msg) => Err(msg),
                Outcome::Panic(msg) => panic!("{msg}"),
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

    /// Wrap a mock transcriber in a factory that hands every worker the same
    /// shared instance (fine for the single-worker default the tests use).
    fn factory_of(mock: Arc<MockTranscriber>) -> TranscriberFactory {
        Arc::new(move || Ok(Arc::clone(&mock) as Arc<dyn FileTranscriber>))
    }

    /// Build flat batch items writing `<name>.<ext>` for each source under `out`.
    fn flat_items(out: &Path, names: &[&str], ext: &str) -> Vec<BatchItem> {
        names
            .iter()
            .map(|n| BatchItem {
                input: out.join(format!("{n}.wav")),
                output: out.join(format!("{n}.{ext}")),
            })
            .collect()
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

        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["hello".into()]),
            Outcome::Ok(vec!["world".into(), "again".into()]),
        ]);
        svc.start_batch(flat_items(&out, &["a", "b"], "txt"), Format::Txt, 1, factory_of(mock))
            .unwrap();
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

        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["ok one".into()]),
            Outcome::Fail("boom".into()),
            Outcome::Ok(vec!["ok three".into()]),
        ]);
        svc.start_batch(flat_items(&out, &["a", "bad", "c"], "txt"), Format::Txt, 1, factory_of(mock))
            .unwrap();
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
    fn panic_is_isolated_and_leaves_the_pool_usable() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        // A file whose engine panics mid-transcription must fail just that file
        // (§14) and leave siblings unaffected.
        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["ok one".into()]),
            Outcome::Panic("engine exploded".into()),
            Outcome::Ok(vec!["ok three".into()]),
        ]);
        svc.start_batch(flat_items(&out, &["a", "boom", "c"], "txt"), Format::Txt, 1, factory_of(mock))
            .unwrap();
        wait_idle(&svc);

        assert_eq!(statuses(&svc), vec!["done", "failed", "done"]);
        assert!(!out.join("boom.txt").exists());
        assert!(out.join("a.txt").exists());
        assert!(out.join("c.txt").exists());

        // The regression this guards: a panicking worker used to leak its pool
        // slot, so the next batch would never spawn a worker and its file would
        // sit `queued` forever. A fresh batch must still run to completion.
        let mock2 = MockTranscriber::new(vec![Outcome::Ok(vec!["later".into()])]);
        svc.start_batch(flat_items(&out, &["d"], "txt"), Format::Txt, 1, factory_of(mock2))
            .unwrap();
        wait_idle(&svc);

        assert_eq!(svc.status().last().unwrap().status, "done");
        assert!(out.join("d.txt").exists());
    }

    #[test]
    fn cancel_batch_drains_remaining_to_cancelled() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        // First file blocks until cancelled; the rest are still queued.
        let mock = MockTranscriber::new(vec![
            Outcome::WaitForCancel,
            Outcome::Ok(vec!["never".into()]),
            Outcome::Ok(vec!["never".into()]),
        ]);
        svc.start_batch(flat_items(&out, &["a", "b", "c"], "txt"), Format::Txt, 1, factory_of(mock))
            .unwrap();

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

        let mock = MockTranscriber::new(vec![
            Outcome::Ok(vec!["first".into()]),
            Outcome::Ok(vec!["second".into()]),
        ]);
        // Cancel the second file before starting; a blocking first file keeps the
        // batch alive long enough for the cancel to land while file 2 is queued.
        svc.cancel_file(999); // out of range is a no-op
        svc.start_batch(flat_items(&out, &["a", "b"], "txt"), Format::Txt, 1, factory_of(mock))
            .unwrap();
        svc.cancel_file(1);
        wait_idle(&svc);

        let final_statuses = statuses(&svc);
        assert_eq!(final_statuses[0], "done");
        assert_eq!(final_statuses[1], "cancelled");
        assert!(out.join("a.txt").exists());
        assert!(!out.join("b.txt").exists());
    }

    #[test]
    fn adding_files_while_active_appends_to_the_queue() {
        let dir = TempDir::new().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let (svc, _rx) = service(&dir);

        // File 0 blocks until cancelled, holding the single worker busy; the add
        // of file 1 must succeed and queue behind it rather than being rejected.
        let mock = MockTranscriber::new(vec![
            Outcome::WaitForCancel,
            Outcome::Ok(vec!["second".into()]),
        ]);
        svc.start_batch(flat_items(&out, &["a"], "txt"), Format::Txt, 1, factory_of(Arc::clone(&mock)))
            .unwrap();

        // Wait until the first file is actually running before adding the second.
        let deadline = Instant::now() + Duration::from_secs(5);
        while svc.status().first().map(|j| j.status.clone()) != Some("running".to_string()) {
            assert!(Instant::now() < deadline, "first file never started");
            std::thread::sleep(Duration::from_millis(2));
        }

        let rows = svc
            .start_batch(flat_items(&out, &["b"], "md"), Format::Md, 1, factory_of(mock))
            .unwrap();
        // The returned queue is the whole thing: the running file plus the new one.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].status, "queued");

        // Releasing the first file lets the appended one run to completion.
        svc.cancel_file(0);
        wait_idle(&svc);
        assert_eq!(statuses(&svc), vec!["cancelled", "done"]);
        assert!(out.join("b.md").exists());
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
            let mut on_progress = move |_stage: FileStage, v: f32| *p.lock().unwrap() = v;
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
        svc.start_batch(flat_items(&out, &["a"], "txt"), Format::Txt, 1, factory_of(mock))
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

    // ─── media discovery helpers ─────────────────────────────────────────────

    #[test]
    fn is_media_matches_requested_extensions_case_insensitively() {
        assert!(is_media(Path::new("a.wav"), MEDIA_EXTS));
        assert!(is_media(Path::new("a.MP3"), MEDIA_EXTS));
        assert!(is_media(Path::new("dir/b.m4a"), MEDIA_EXTS));
        assert!(!is_media(Path::new("a.txt"), MEDIA_EXTS));
        assert!(!is_media(Path::new("a"), MEDIA_EXTS));
        // A narrowed set only matches its own extensions.
        assert!(is_media(Path::new("a.wav"), &["wav"]));
        assert!(!is_media(Path::new("a.mp3"), &["wav"]));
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
    fn collect_media_recurses_and_honors_ext_filter_and_skip() {
        let dir = TempDir::new().unwrap();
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

        // Default extensions, skipping the output tree.
        let mut found = Vec::new();
        collect_media(root, MEDIA_EXTS, Some(&root.join("out")), &mut found);
        let mut names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["a.wav", "b.mp3"]);

        // Narrowing to wav drops the mp3.
        let mut wavs = Vec::new();
        collect_media(root, &["wav"], Some(&root.join("out")), &mut wavs);
        let names: Vec<String> = wavs
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["a.wav"]);
    }
}
