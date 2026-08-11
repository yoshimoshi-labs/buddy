//! Owns the audio pipeline on a dedicated thread.
//!
//! The cpal stream (which carries `!Send` CoreAudio pointers) is created and
//! dropped entirely on this service's own thread — it never crosses a thread
//! boundary — so the old `unsafe impl Send for AppState` is gone. Commands talk
//! to the thread over a control channel and get a reply for the operations that
//! can fail (start) or must complete before returning (stop).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::session::{Mutation, SessionStatus};
use crate::settings::Settings;
use crate::transcript::TranscriptEntry;

use super::live_transcription::{make_live_transcriber, LiveTranscriber};
use super::{ModelService, SessionService};

/// Control messages for the pipeline thread.
enum Command {
    Start {
        /// Handles the live-transcriber factory needs: which engine, and (for the
        /// Whisper arm) the models to load lazily. The Apple arm ignores `models`.
        models: Arc<ModelService>,
        // Boxed: `Settings` is large and would bloat every `Command` variant.
        settings: Box<Settings>,
        reply: Sender<Result<(), String>>,
    },
    Pause,
    Resume,
    Stop {
        reply: Sender<()>,
    },
}

#[derive(Default)]
struct Flags {
    recording: bool,
    paused: bool,
}

pub struct RecordingService {
    cmd_tx: Mutex<Sender<Command>>,
    flags: Mutex<Flags>,
    /// Mirrors `flags.recording` as a lock-free flag other services can poll
    /// without taking the flags mutex — the folder watcher reads it to defer its
    /// own heavy transcription while a live session holds the engine.
    active: Arc<AtomicBool>,
}

impl RecordingService {
    /// Spawn the pipeline thread. Transcript output is routed into `session`.
    pub fn new(session: Arc<SessionService>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        std::thread::Builder::new()
            .name("recording-service".into())
            .spawn(move || pipeline_loop(cmd_rx, session))
            .expect("spawn recording-service thread");
        Self {
            cmd_tx: Mutex::new(cmd_tx),
            flags: Mutex::new(Flags::default()),
            active: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.flags.lock().unwrap().recording
    }

    /// A shared handle to the lock-free "recording active" flag, for services
    /// (e.g. the folder watcher) that need to poll it from another thread.
    pub fn active_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.active)
    }

    /// Start a live session. Engine selection (`settings.transcription_engine`)
    /// and lazy model loading are resolved by the factory *on the pipeline
    /// thread*, so the cpal stream is created where it lives.
    pub fn start(&self, models: Arc<ModelService>, settings: Settings) -> Result<(), String> {
        let settings = Box::new(settings);
        {
            let flags = self.flags.lock().unwrap();
            if flags.recording {
                return Err("Already recording".to_string());
            }
        }

        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::Start { models, settings, reply: reply_tx })?;
        reply_rx
            .recv()
            .map_err(|_| "Recording thread stopped".to_string())??;

        let mut flags = self.flags.lock().unwrap();
        flags.recording = true;
        flags.paused = false;
        self.active.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        {
            let flags = self.flags.lock().unwrap();
            if !flags.recording || flags.paused {
                return Ok(());
            }
        }
        self.send(Command::Pause)?;
        self.flags.lock().unwrap().paused = true;
        Ok(())
    }

    pub fn resume(&self) -> Result<(), String> {
        {
            let flags = self.flags.lock().unwrap();
            if !flags.recording || !flags.paused {
                return Ok(());
            }
        }
        self.send(Command::Resume)?;
        self.flags.lock().unwrap().paused = false;
        Ok(())
    }

    /// Stop the pipeline. Blocks until the pipeline thread confirms it has torn
    /// down the stream, so callers can safely render/export afterwards.
    pub fn stop(&self) -> Result<(), String> {
        {
            let mut flags = self.flags.lock().unwrap();
            if !flags.recording {
                return Err("Not recording".to_string());
            }
            flags.recording = false;
            flags.paused = false;
            self.active.store(false, Ordering::SeqCst);
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::Stop { reply: reply_tx })?;
        reply_rx.recv().map_err(|_| "Recording thread stopped".to_string())?;
        Ok(())
    }

    /// Stop the pipeline if recording, ignoring the "not recording" error.
    /// Used on window close where we don't care about the current phase.
    pub fn stop_if_running(&self) {
        if self.is_recording() {
            let _ = self.stop();
        }
    }

    fn send(&self, cmd: Command) -> Result<(), String> {
        self.cmd_tx
            .lock()
            .unwrap()
            .send(cmd)
            .map_err(|_| "Recording thread stopped".to_string())
    }
}

/// The pipeline thread. Owns the (`!Send`) `AudioPipeline` for its whole life;
/// the value never leaves this stack frame.
fn pipeline_loop(cmd_rx: Receiver<Command>, session: Arc<SessionService>) {
    // `Box<dyn LiveTranscriber>` is `!Send` (owns the cpal stream) and never
    // leaves this thread — the whole reason the pipeline lives here.
    let mut pipeline: Option<Box<dyn LiveTranscriber>> = None;

    for cmd in cmd_rx {
        match cmd {
            Command::Start { models, settings, reply } => {
                let (transcript_tx, transcript_rx) = mpsc::channel::<TranscriptEntry>();
                let choice = settings.transcription_engine;
                match make_live_transcriber(choice, &models, &settings, transcript_tx) {
                    Ok((live, status_rx)) => {
                        pipeline = Some(live);
                        session.set_status(SessionStatus::Recording);
                        spawn_transcript_forwarder(transcript_rx, Arc::clone(&session));
                        spawn_status_forwarder(status_rx, Arc::clone(&session));
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Command::Pause => {
                if let Some(p) = &pipeline {
                    p.pause();
                    session.set_status(SessionStatus::Paused);
                }
            }
            Command::Resume => {
                if let Some(p) = &pipeline {
                    p.resume();
                    session.set_status(SessionStatus::Recording);
                }
            }
            Command::Stop { reply } => {
                // Take and stop the pipeline; dropping its senders closes the
                // forwarder threads once they drain the last entries.
                if let Some(p) = pipeline.take() {
                    p.stop();
                }
                session.set_status(SessionStatus::Idle);
                let _ = reply.send(());
            }
        }
    }
}

/// Route transcript entries from the pipeline into the session — the same
/// write path as a user edit.
fn spawn_transcript_forwarder(rx: Receiver<TranscriptEntry>, session: Arc<SessionService>) {
    std::thread::Builder::new()
        .name("transcript-forwarder".into())
        .spawn(move || {
            for entry in rx {
                session.apply(Mutation::UpsertTranscript(entry));
            }
        })
        .ok();
}

/// Forward supervisor health updates onto the session-event stream (§3.4).
fn spawn_status_forwarder(
    rx: Receiver<crate::audio::supervisor::SystemAudioStatus>,
    session: Arc<SessionService>,
) {
    std::thread::Builder::new()
        .name("status-forwarder".into())
        .spawn(move || {
            for status in rx {
                session.emit_audio_status(status);
            }
        })
        .ok();
}
