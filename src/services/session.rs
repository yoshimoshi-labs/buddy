//! The single writer for the session aggregate.
//!
//! Every change funnels through [`SessionService::apply`]: lock → journal →
//! mutate → emit. Pipeline output, user edits, and note/thread commands all
//! take this one path, so there is exactly one place the session changes and
//! one event shape the frontend consumes.

use std::sync::{Arc, Mutex};

use crate::audio::supervisor::SystemAudioStatus;
use crate::session::{
    self, Format, Mutation, Session, SessionEvent, SessionSnapshotDto, SessionStatus,
};
use crate::store::{SessionHandle, SessionStore};

use super::EventSink;

pub struct SessionService {
    session: Mutex<Session>,
    sink: Arc<dyn EventSink>,
    store: Arc<SessionStore>,
    handle: Mutex<Option<SessionHandle>>,
}

impl SessionService {
    pub fn new(sink: Arc<dyn EventSink>, store: Arc<SessionStore>) -> Self {
        let session = Session::new();
        let handle = store.create_handle(&session).ok();
        Self {
            session: Mutex::new(session),
            sink,
            store,
            handle: Mutex::new(handle),
        }
    }

    /// Apply a mutation and broadcast the resulting `session-event` (if any).
    pub fn apply(&self, mutation: Mutation) {
        // Reset: compact old session first, then replace, then create new handle.
        if let Mutation::Reset = &mutation {
            {
                let s = self.session.lock().unwrap();
                let guard = self.handle.lock().unwrap();
                if let Some(handle) = &*guard {
                    handle.compact(&s);
                }
            }

            let events = {
                let mut s = self.session.lock().unwrap();
                session::apply(&mut s, mutation)
            };

            let new_handle = {
                let s = self.session.lock().unwrap();
                self.store.create_handle(&s).ok()
            };
            *self.handle.lock().unwrap() = new_handle;

            for ev in &events {
                self.sink.emit_session(ev);
            }
            return;
        }

        // All other mutations: journal first, then apply.
        {
            let guard = self.handle.lock().unwrap();
            if let Some(handle) = &*guard {
                handle.append(&mutation); // borrows mutation
            }
        } // guard + borrow of mutation released here

        let events = {
            let mut s = self.session.lock().unwrap();
            session::apply(&mut s, mutation) // moves mutation
        };
        for ev in &events {
            self.sink.emit_session(ev);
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

    /// Emit a raw session event that does NOT mutate session state.
    /// Used for streaming thread-delta and thread-error events.
    pub fn emit_raw(&self, event: &SessionEvent) {
        self.sink.emit_session(event);
    }

    /// Replace the active session with a previously stored one and broadcast
    /// the replacement to the frontend. The restored session's status is forced
    /// to `Idle` so the user can start a new recording on top of it.
    pub fn replace(&self, mut session: Session) {
        // Compact the outgoing session before discarding it.
        {
            let s = self.session.lock().unwrap();
            let guard = self.handle.lock().unwrap();
            if let Some(handle) = &*guard {
                handle.compact(&s);
            }
        }

        session.status = SessionStatus::Idle;
        let dto = SessionSnapshotDto::from(&session);

        {
            let mut s = self.session.lock().unwrap();
            *s = session;
        }

        let new_handle = {
            let s = self.session.lock().unwrap();
            self.store.create_handle(&s).ok()
        };
        *self.handle.lock().unwrap() = new_handle;

        self.sink.emit_session(&SessionEvent::SessionReplaced { session: dto });
    }

    /// Write the current snapshot and truncate the journal (called on stop/close).
    pub fn compact(&self) {
        let s = self.session.lock().unwrap();
        let guard = self.handle.lock().unwrap();
        if let Some(handle) = &*guard {
            handle.compact(&s);
        }
    }
}
