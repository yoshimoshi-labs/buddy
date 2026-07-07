//! The single writer for the session aggregate.
//!
//! Every change funnels through [`SessionService::apply`]: lock → mutate →
//! emit. Pipeline output, user edits, and note/thread commands all take this
//! one path, so there is exactly one place the session changes and one event
//! shape the frontend consumes.

use std::sync::{Arc, Mutex};

use crate::audio::supervisor::SystemAudioStatus;
use crate::session::{
    self, Format, Mutation, Session, SessionEvent, SessionSnapshotDto, SessionStatus,
};

use super::EventSink;

pub struct SessionService {
    session: Mutex<Session>,
    sink: Arc<dyn EventSink>,
}

impl SessionService {
    pub fn new(sink: Arc<dyn EventSink>) -> Self {
        Self { session: Mutex::new(Session::new()), sink }
    }

    /// Apply a mutation and broadcast the resulting `session-event` (if any).
    pub fn apply(&self, mutation: Mutation) {
        let event = {
            let mut s = self.session.lock().unwrap();
            session::apply(&mut s, mutation)
        };
        if let Some(event) = event {
            self.sink.emit_session(&event);
        }
    }

    /// Convenience for the recording lifecycle.
    pub fn set_status(&self, status: SessionStatus) {
        self.apply(Mutation::SetStatus(status));
    }

    /// Forward a system-audio health update onto the session-event stream.
    /// This is view-only (it doesn't mutate the session), so it bypasses `apply`.
    pub fn emit_audio_status(&self, status: SystemAudioStatus) {
        let status = match status {
            SystemAudioStatus::Running => "running",
            SystemAudioStatus::Reconnecting => "reconnecting",
            SystemAudioStatus::MicOnly => "mic_only",
            SystemAudioStatus::Disabled => "disabled",
        };
        self.sink
            .emit_session(&SessionEvent::AudioStatus { status: status.to_string() });
    }

    /// A full snapshot for the initial frontend load.
    pub fn snapshot(&self) -> SessionSnapshotDto {
        SessionSnapshotDto::from(&*self.session.lock().unwrap())
    }

    /// Render the current session to the given export format.
    pub fn render(&self, format: Format) -> String {
        session::render(&self.session.lock().unwrap(), format)
    }

    /// Read-only access to the session under the lock, for the rare command
    /// that needs to inspect it (e.g. resolving a thread for rerun).
    pub fn with_session<R>(&self, f: impl FnOnce(&Session) -> R) -> R {
        f(&self.session.lock().unwrap())
    }
}
