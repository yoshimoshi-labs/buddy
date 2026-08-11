//! Live (real-time recording) transcription behind one interface.
//!
//! This is the live-session peer of [`file_transcription`](super::file_transcription):
//! the honest altitude for polymorphism is "run a live session", *not* the
//! low-level `transcribe(&[f32])` chunk trait. Whisper and Apple are two types
//! behind [`LiveTranscriber`]; [`make_live_transcriber`] is the single place that
//! names a concrete engine (the strategy pattern), exactly mirroring
//! [`make_file_transcriber`](super::make_file_transcriber).
//!
//! - [`WhisperLiveTranscriber`] wraps the existing [`AudioPipeline`] (mic + system
//!   capture → Silero VAD/segmenter → preview/confirmed Whisper workers).
//! - [`AppleLiveTranscriber`] captures the same PCM (mic via cpal, system via the
//!   `buddy-sck-helper`) but pipes it into long-running `buddy-speech-helper --live`
//!   processes — one per speaker — that run Apple's `SpeechAnalyzer` with volatile
//!   results. Volatile results map to provisional entries and finals replace them,
//!   matching the Whisper preview/confirmed model.
//!
//! Both emit [`TranscriptEntry`] values on a channel and expose the same
//! pause/resume/stop lifecycle, so [`RecordingService`](super::RecordingService)
//! talks only to `Box<dyn LiveTranscriber>`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ringbuf::traits::{Consumer, Observer};
use ringbuf::HeapCons;
use serde::Deserialize;
use uuid::Uuid;

use crate::audio::pipeline::{AudioPipeline, PipelineConfig};
use crate::audio::supervisor::SystemAudioStatus;
use crate::audio::{mic, system};
use crate::settings::{EngineChoice, Settings};
use crate::transcript::{EntryState, Speaker, TranscriptEntry};

use super::ModelService;

/// Minimum macOS major version for the native Apple `SpeechAnalyzer` engine.
const APPLE_ENGINE_MIN_MACOS: u32 = 26;

/// Name of the Swift helper; in `--live` mode it reads PCM on stdin and streams
/// result lines on stdout.
const SPEECH_HELPER: &str = "buddy-speech-helper";

// ─── the interface (honest altitude: "run a live session") ───────────────────

/// A running live transcription session. Implementations own their capture and
/// worker threads; the trait object lives entirely on the recording thread (cpal
/// streams are `!Send`), so it is intentionally *not* `Send`.
pub trait LiveTranscriber {
    /// Stop feeding the mic (matches [`AudioPipeline::pause`], which pauses mic
    /// capture only).
    fn pause(&self);
    /// Resume mic capture after a [`pause`](Self::pause).
    fn resume(&self);
    /// Tear the session down, joining all workers before returning so the caller
    /// can safely render/export afterwards.
    fn stop(self: Box<Self>);
}

// ─── engine factory (the one place that names concrete engines) ──────────────

/// Build the live transcriber for the chosen engine and start it. This is the
/// *single* strategy decision point for live sessions: everything downstream is
/// `dyn LiveTranscriber`. Like [`make_file_transcriber`](super::make_file_transcriber),
/// the Whisper engines are loaded lazily inside the `Whisper` arm only, so the
/// Apple path never touches [`ModelService`].
///
/// Returns the transcriber plus the `SystemAudioStatus` stream the UI status bar
/// consumes. Must be called on the recording thread (it starts a cpal stream).
pub fn make_live_transcriber(
    choice: EngineChoice,
    models: &ModelService,
    settings: &Settings,
    transcript_tx: Sender<TranscriptEntry>,
) -> Result<(Box<dyn LiveTranscriber>, Receiver<SystemAudioStatus>), String> {
    match choice {
        EngineChoice::Whisper => {
            let (preview, confirmed) = models.load_recording_engines()?;
            let config = PipelineConfig {
                speech_threshold: settings.speech_threshold,
                silence_endpoint_ms: settings.silence_endpoint_ms,
                no_speech_thold: settings.no_speech_thold,
                language: settings.transcription_language.clone(),
            };
            let (pipeline, status_rx) = AudioPipeline::start(
                transcript_tx,
                preview,
                confirmed,
                settings.selected_apps.clone(),
                settings.allow_preview,
                config,
            )
            .map_err(|e| e.to_string())?;
            Ok((Box::new(WhisperLiveTranscriber { pipeline }), status_rx))
        }
        EngineChoice::Apple => {
            let (apple, status_rx) = AppleLiveTranscriber::start(settings, transcript_tx)?;
            Ok((Box::new(apple), status_rx))
        }
    }
}

// ─── Whisper ─────────────────────────────────────────────────────────────────

/// Wraps the existing [`AudioPipeline`] behind [`LiveTranscriber`]. The pipeline
/// already emits provisional (preview) and confirmed entries, so this is a thin
/// lifecycle adapter.
pub struct WhisperLiveTranscriber {
    pipeline: AudioPipeline,
}

impl LiveTranscriber for WhisperLiveTranscriber {
    fn pause(&self) {
        self.pipeline.pause();
    }
    fn resume(&self) {
        self.pipeline.resume();
    }
    fn stop(self: Box<Self>) {
        self.pipeline.stop();
    }
}

// ─── Apple ───────────────────────────────────────────────────────────────────

/// One line of the `buddy-speech-helper --live` stdout protocol. Tagged by
/// `type`; the minimum needed is `volatile.text` / `final.text`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum LiveMsg {
    /// Locale asset download progress (first run only). Informational.
    Asset {
        #[allow(dead_code)]
        state: String,
        #[serde(default)]
        #[allow(dead_code)]
        progress: Option<f32>,
    },
    /// A partial (still-changing) hypothesis → provisional entry.
    Volatile { text: String },
    /// A committed segment → confirmed entry, with an audio time range and a mean
    /// `.transcriptionConfidence` (0–1) when the model reported one.
    Final {
        #[serde(default)]
        #[allow(dead_code)]
        start_ms: Option<u64>,
        #[serde(default)]
        #[allow(dead_code)]
        end_ms: Option<u64>,
        text: String,
        #[serde(default)]
        confidence: Option<f32>,
    },
    /// Emitted after stdin EOF once the analyzer finalizes; terminates the stream.
    Done,
    Error { message: String },
}

/// Per-session Apple `--live` options derived from [`Settings`]. `volatile` gates
/// partial (preview) results on the app's `allow_preview`; `fast` maps to
/// `.fastResults` (responsiveness over accuracy); `glossary` feeds
/// `AnalysisContext.contextualStrings`; `min_confidence` drops confirmed results
/// below the given mean confidence (0.0 keeps everything).
#[derive(Clone)]
struct LiveOpts {
    volatile: bool,
    fast: bool,
    min_confidence: f32,
    glossary: Vec<String>,
}

/// Native on-device live transcriber: a peer of [`WhisperLiveTranscriber`]. Mic
/// PCM (cpal) and, when apps are selected, system PCM (`buddy-sck-helper`) are
/// each piped into a dedicated `buddy-speech-helper --live` process so the two
/// speakers stay distinct ([`Speaker::You`] / [`Speaker::Them`]) — Apple's
/// `SpeechAnalyzer` tags no speaker, so one process per source is the seam.
pub struct AppleLiveTranscriber {
    mic: mic::MicCapture,
    mic_helper: SpeechStream,
    system: Option<SystemStream>,
    /// Held open for the session so the status stream stays alive (dropped on
    /// stop, which ends the forwarder) — mirrors the Whisper supervisor.
    _status_tx: Sender<SystemAudioStatus>,
}

/// System-audio side of an Apple live session: the `buddy-sck-helper` capture,
/// the Apple `--live` process it feeds, and a watcher that downgrades the UI to
/// `MicOnly` if the capture dies (best-effort parity with the Whisper supervisor).
struct SystemStream {
    capture: system::SystemCapture,
    stream: SpeechStream,
    watcher: Option<JoinHandle<()>>,
    watcher_stop: Arc<AtomicBool>,
}

impl SystemStream {
    fn stop(mut self) {
        self.watcher_stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.watcher.take() {
            let _ = w.join();
        }
        // Stop the Apple helper first (drains trailing results), then the capture.
        self.stream.stop();
        self.capture.stop();
    }
}

impl AppleLiveTranscriber {
    /// Start capture + Apple helpers. Fails fast on an unsupported host or a
    /// missing helper binary. System audio is best-effort: a failure to start it
    /// degrades to mic-only rather than failing the whole session.
    fn start(
        settings: &Settings,
        transcript_tx: Sender<TranscriptEntry>,
    ) -> Result<(Self, Receiver<SystemAudioStatus>), String> {
        if !crate::platform::macos_at_least(APPLE_ENGINE_MIN_MACOS) {
            return Err(format!(
                "Apple transcription requires macOS {APPLE_ENGINE_MIN_MACOS} (Tahoe) or later"
            ));
        }
        let binary = crate::settings::find_helper_binary(SPEECH_HELPER).map_err(|e| e.to_string())?;
        let locale = settings.transcription_language.clone();
        let opts = LiveOpts {
            volatile: settings.allow_preview,
            fast: settings.fast_results,
            min_confidence: settings.apple_min_confidence,
            glossary: settings.transcription_glossary.clone(),
        };

        // --- Mic path (always on) ---
        let (mic_producer, mic_consumer) = mic::create_ring_buffer();
        let mic = mic::MicCapture::start(mic_producer).map_err(|e| e.to_string())?;
        let mic_helper = SpeechStream::start(
            &binary,
            &locale,
            opts.clone(),
            mic_consumer,
            Speaker::You,
            transcript_tx.clone(),
        )?;

        // --- System path (only when apps are selected; best-effort) ---
        let (status_tx, status_rx) = mpsc::channel();
        let system = if settings.selected_apps.is_empty() {
            let _ = status_tx.send(SystemAudioStatus::Disabled);
            None
        } else {
            match Self::start_system(&binary, &locale, opts, &settings.selected_apps, &transcript_tx) {
                Ok(sys) => {
                    let _ = status_tx.send(SystemAudioStatus::Running);
                    Some(Self::watch_system(sys, status_tx.clone()))
                }
                Err(e) => {
                    log::warn!("Apple system audio unavailable: {e}");
                    let _ = status_tx.send(SystemAudioStatus::MicOnly);
                    None
                }
            }
        };

        Ok((Self { mic, mic_helper, system, _status_tx: status_tx }, status_rx))
    }

    /// Spawn the system capture (`buddy-sck-helper`) and its Apple `--live` process.
    fn start_system(
        binary: &Path,
        locale: &str,
        opts: LiveOpts,
        apps: &[String],
        transcript_tx: &Sender<TranscriptEntry>,
    ) -> Result<(system::SystemCapture, SpeechStream, Receiver<()>), String> {
        let (producer, consumer) = system::create_ring_buffer();
        let (capture, eof_rx) =
            system::SystemCapture::start(producer, apps).map_err(|e| e.to_string())?;
        let stream =
            SpeechStream::start(binary, locale, opts, consumer, Speaker::Them, transcript_tx.clone())?;
        Ok((capture, stream, eof_rx))
    }

    /// Wire an EOF watcher onto a started system stream so a capture crash emits
    /// `MicOnly` (the session itself never stops — mic keeps going).
    fn watch_system(
        started: (system::SystemCapture, SpeechStream, Receiver<()>),
        status_tx: Sender<SystemAudioStatus>,
    ) -> SystemStream {
        let (capture, stream, eof_rx) = started;
        let watcher_stop = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&watcher_stop);
        let watcher = std::thread::Builder::new()
            .name("apple-system-watcher".into())
            .spawn(move || loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                match eof_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = status_tx.send(SystemAudioStatus::MicOnly);
                        return;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                }
            })
            .ok();
        SystemStream { capture, stream, watcher, watcher_stop }
    }
}

impl LiveTranscriber for AppleLiveTranscriber {
    fn pause(&self) {
        self.mic.pause();
    }
    fn resume(&self) {
        self.mic.resume();
    }
    fn stop(self: Box<Self>) {
        let AppleLiveTranscriber { mic, mic_helper, system, .. } = *self;
        // Helpers first (close stdin → helper finalizes trailing results), then
        // captures; dropping `mic` stops the cpal stream.
        mic_helper.stop();
        if let Some(sys) = system {
            sys.stop();
        }
        drop(mic);
    }
}

// ─── one Apple `--live` process ──────────────────────────────────────────────

/// A single `buddy-speech-helper --live` process: a pump thread draining a PCM
/// ring into its stdin, and a reader thread turning its stdout result lines into
/// [`TranscriptEntry`] values on `transcript_tx`.
struct SpeechStream {
    child: Child,
    pump: JoinHandle<()>,
    reader: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

impl SpeechStream {
    fn start(
        binary: &Path,
        locale: &str,
        opts: LiveOpts,
        consumer: HeapCons<f32>,
        speaker: Speaker,
        transcript_tx: Sender<TranscriptEntry>,
    ) -> Result<Self, String> {
        let mut command = Command::new(binary);
        command.arg("--live").arg("--locale").arg(locale);
        if opts.volatile {
            command.arg("--volatile");
        }
        if opts.fast {
            command.arg("--fast");
        }
        if !opts.glossary.is_empty() {
            // Newline-joined; the helper splits and trims (see `--contextual`).
            command.arg("--contextual").arg(opts.glossary.join("\n"));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("spawning {SPEECH_HELPER} --live: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("{SPEECH_HELPER} produced no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{SPEECH_HELPER} produced no stdout"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let pump = {
            let stop = Arc::clone(&stop);
            std::thread::Builder::new()
                .name("apple-pcm-pump".into())
                .spawn(move || pump_pcm(consumer, stdin, stop))
                .map_err(|e| e.to_string())?
        };
        let min_confidence = opts.min_confidence;
        let reader = std::thread::Builder::new()
            .name("apple-result-reader".into())
            .spawn(move || read_results(stdout, speaker, min_confidence, transcript_tx))
            .map_err(|e| e.to_string())?;

        Ok(Self { child, pump, reader, stop })
    }

    fn stop(self) {
        // Signal the pump to stop; it drops the child's stdin on exit, which the
        // helper sees as EOF and finalizes through.
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.pump.join();

        // Give the helper a short grace to finalize and exit on its own (so the
        // reader drains any trailing final result), then force-kill.
        let mut child = self.child;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    break;
                }
            }
        }
        let _ = child.wait();
        let _ = self.reader.join();
    }
}

/// Drain the PCM ring into `stdin` as little-endian f32 bytes until `stop` is set;
/// dropping `stdin` on return signals EOF to the helper.
fn pump_pcm(mut consumer: HeapCons<f32>, mut stdin: std::process::ChildStdin, stop: Arc<AtomicBool>) {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let available = consumer.occupied_len();
        if available == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        buf.clear();
        for _ in 0..available {
            if let Some(s) = consumer.try_pop() {
                buf.extend_from_slice(&s.to_le_bytes());
            }
        }
        if stdin.write_all(&buf).is_err() {
            break; // helper gone
        }
    }
}

/// Read helper stdout line-by-line, mapping each result to a [`TranscriptEntry`].
fn read_results(
    stdout: std::process::ChildStdout,
    speaker: Speaker,
    min_confidence: f32,
    transcript_tx: Sender<TranscriptEntry>,
) {
    let mut pending: Option<Uuid> = None;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break }; // pipe closed
        if line.trim().is_empty() {
            continue;
        }
        if let Some(entry) = map_live_line(&line, &mut pending, speaker, min_confidence) {
            if transcript_tx.send(entry).is_err() {
                break; // session torn down
            }
        }
    }
}

/// Map one helper line to a transcript entry, threading `pending` so consecutive
/// volatile results for the same in-progress utterance share a `utterance_id`
/// (upserting onto one entry) and the final result replaces it. Resetting
/// `pending` on a final starts a fresh id for the next utterance — the same
/// provisional→confirmed replacement the Whisper preview/confirmed path relies on.
///
/// A final whose confidence is below `min_confidence` (when > 0) is treated as
/// nothing said: if a preview is on screen it is confirmed with empty text (which
/// the reducer drops, clearing the preview); otherwise it is discarded outright.
fn map_live_line(
    line: &str,
    pending: &mut Option<Uuid>,
    speaker: Speaker,
    min_confidence: f32,
) -> Option<TranscriptEntry> {
    match serde_json::from_str::<LiveMsg>(line) {
        Ok(LiveMsg::Volatile { text }) => {
            let id = *pending.get_or_insert_with(Uuid::new_v4);
            Some(live_entry(id, speaker, text, EntryState::Provisional))
        }
        Ok(LiveMsg::Final { text, confidence, .. }) => {
            let below = min_confidence > 0.0 && confidence.is_some_and(|c| c < min_confidence);
            match (pending.take(), below) {
                // Below threshold with a preview showing: clear it with an empty final.
                (Some(id), true) => Some(live_entry(id, speaker, String::new(), EntryState::Confirmed)),
                // Below threshold, nothing on screen: drop it entirely.
                (None, true) => None,
                // Accepted: confirm on the preview's id, or a fresh one.
                (Some(id), false) => Some(live_entry(id, speaker, text, EntryState::Confirmed)),
                (None, false) => Some(live_entry(Uuid::new_v4(), speaker, text, EntryState::Confirmed)),
            }
        }
        Ok(LiveMsg::Error { message }) => {
            log::warn!("{SPEECH_HELPER} --live error: {message}");
            None
        }
        Ok(LiveMsg::Asset { .. }) | Ok(LiveMsg::Done) => None,
        Err(e) => {
            log::warn!("{SPEECH_HELPER} --live: unparseable line: {e}: {line}");
            None
        }
    }
}

/// Build a live transcript entry. `source_offset_ms` is `None` for live sources
/// (matching the Whisper live path — the offset is a file-mode concept).
fn live_entry(id: Uuid, speaker: Speaker, text: String, state: EntryState) -> TranscriptEntry {
    TranscriptEntry {
        utterance_id: id,
        speaker,
        text,
        state,
        timestamp: std::time::SystemTime::now(),
        source_offset_ms: None,
    }
}

// ─── tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volatile_updates_share_id_then_final_replaces() {
        let mut pending = None;

        let v1 = map_live_line(r#"{"type":"volatile","text":"he"}"#, &mut pending, Speaker::You, 0.0)
            .unwrap();
        assert_eq!(v1.state, EntryState::Provisional);
        assert_eq!(v1.text, "he");
        assert_eq!(v1.speaker, Speaker::You);

        let v2 = map_live_line(r#"{"type":"volatile","text":"hello"}"#, &mut pending, Speaker::You, 0.0)
            .unwrap();
        // Same in-progress utterance → same id, so the session upserts onto v1.
        assert_eq!(v2.utterance_id, v1.utterance_id);

        let f = map_live_line(
            r#"{"type":"final","start_ms":0,"end_ms":900,"text":"hello world"}"#,
            &mut pending,
            Speaker::You,
            0.0,
        )
        .unwrap();
        assert_eq!(f.state, EntryState::Confirmed);
        assert_eq!(f.utterance_id, v1.utterance_id, "final replaces the provisional entry");
        assert_eq!(f.text, "hello world");
        assert!(pending.is_none(), "pending id cleared after final");
    }

    #[test]
    fn final_after_final_gets_fresh_id() {
        let mut pending = None;
        let f1 = map_live_line(r#"{"type":"final","text":"one"}"#, &mut pending, Speaker::Them, 0.0)
            .unwrap();
        let f2 = map_live_line(r#"{"type":"final","text":"two"}"#, &mut pending, Speaker::Them, 0.0)
            .unwrap();
        assert_ne!(f1.utterance_id, f2.utterance_id);
        assert_eq!(f2.speaker, Speaker::Them);
    }

    #[test]
    fn asset_error_and_garbage_lines_yield_no_entry() {
        let mut pending = None;
        assert!(map_live_line(
            r#"{"type":"asset","state":"downloading","progress":0.4}"#,
            &mut pending,
            Speaker::You,
            0.0,
        )
        .is_none());
        assert!(map_live_line(r#"{"type":"error","message":"boom"}"#, &mut pending, Speaker::You, 0.0)
            .is_none());
        assert!(map_live_line("not json", &mut pending, Speaker::You, 0.0).is_none());
        assert!(map_live_line(r#"{"type":"done"}"#, &mut pending, Speaker::You, 0.0).is_none());
        assert!(pending.is_none(), "non-result lines never seed a pending id");
    }

    #[test]
    fn low_confidence_final_with_preview_clears_it() {
        let mut pending = None;
        // Preview shows, then a low-confidence final for the same utterance.
        let v = map_live_line(r#"{"type":"volatile","text":"umm"}"#, &mut pending, Speaker::You, 0.6)
            .unwrap();
        let f = map_live_line(
            r#"{"type":"final","text":"umm","confidence":0.2}"#,
            &mut pending,
            Speaker::You,
            0.6,
        )
        .unwrap();
        // Same id (upserts onto the preview) but empty text — the reducer drops it.
        assert_eq!(f.utterance_id, v.utterance_id);
        assert_eq!(f.state, EntryState::Confirmed);
        assert_eq!(f.text, "");
        assert!(pending.is_none());
    }

    #[test]
    fn low_confidence_final_without_preview_is_dropped() {
        let mut pending = None;
        let out = map_live_line(
            r#"{"type":"final","text":"noise","confidence":0.1}"#,
            &mut pending,
            Speaker::Them,
            0.6,
        );
        assert!(out.is_none(), "no preview on screen → nothing emitted");
    }

    #[test]
    fn confident_and_unscored_finals_pass_through() {
        let mut pending = None;
        // Above threshold: kept.
        let hi = map_live_line(
            r#"{"type":"final","text":"clear","confidence":0.9}"#,
            &mut pending,
            Speaker::You,
            0.6,
        )
        .unwrap();
        assert_eq!(hi.text, "clear");
        // No confidence reported: never filtered, regardless of threshold.
        let none = map_live_line(r#"{"type":"final","text":"kept"}"#, &mut pending, Speaker::You, 0.6)
            .unwrap();
        assert_eq!(none.text, "kept");
    }

    /// Drive a real `SpeechStream` against a fake helper script that ignores its
    /// stdin and emits canned result lines — the same "fake helper" approach the
    /// file transcriber tests use, so no real Apple/audio calls run.
    #[test]
    #[cfg(unix)]
    fn speech_stream_reads_fake_helper_results() {
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let helper = dir.path().join("fake-live-helper");
        std::fs::write(
            &helper,
            r#"#!/bin/sh
# Ignore stdin; emit a volatile then a final, then a done and exit.
echo '{"type":"volatile","text":"partial"}'
echo '{"type":"final","start_ms":0,"end_ms":500,"text":"partial done"}'
echo '{"type":"done"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        // A ring the pump can drain (we never feed it — the fake ignores stdin).
        let (_producer, consumer) = mic::create_ring_buffer();
        let (tx, rx) = mpsc::channel();
        let opts = LiveOpts { volatile: true, fast: false, min_confidence: 0.0, glossary: Vec::new() };
        let stream = SpeechStream::start(&helper, "en", opts, consumer, Speaker::You, tx)
            .expect("start stream");

        let first = rx.recv_timeout(Duration::from_secs(5)).expect("provisional entry");
        assert_eq!(first.state, EntryState::Provisional);
        assert_eq!(first.text, "partial");

        let second = rx.recv_timeout(Duration::from_secs(5)).expect("confirmed entry");
        assert_eq!(second.state, EntryState::Confirmed);
        assert_eq!(second.text, "partial done");
        assert_eq!(
            second.utterance_id, first.utterance_id,
            "final replaces the provisional entry"
        );

        stream.stop();
    }
}
