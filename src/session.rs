//! The session aggregate: the one domain object the backend owns.
//!
//! A [`Session`] holds the transcript entries, the notes, and the LLM threads
//! for one recording. It is mutated in exactly one place — [`apply`] — which
//! takes a [`Mutation`] and returns the [`SessionEvent`] the frontend should
//! see (or `None` when the mutation was a no-op). This keeps the write path
//! single-threaded-in-spirit and makes the whole model unit-testable without
//! Tauri, HTTP, or the filesystem.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::transcript::{format_line, upsert_entry, EntryState, TranscriptEntry};

// ─── domain types ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Recording,
    Paused,
    Ended,
}

impl SessionStatus {
    pub fn wire(self) -> &'static str {
        match self {
            SessionStatus::Idle => "idle",
            SessionStatus::Recording => "recording",
            SessionStatus::Paused => "paused",
            SessionStatus::Ended => "ended",
        }
    }
}

/// Stable anchoring — a note or thread hangs off an utterance id, never an
/// index, so edits and future reordering can't silently misplace it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// Before all entries.
    Top,
    /// Immediately after the entry with this `utterance_id`.
    AfterEntry(Uuid),
}

impl Anchor {
    /// Wire form: `None` for `Top`, `Some(id)` for `AfterEntry`.
    pub fn to_wire(&self) -> Option<String> {
        match self {
            Anchor::Top => None,
            Anchor::AfterEntry(id) => Some(id.to_string()),
        }
    }

    /// Parse the wire form back into an `Anchor`. `None` → `Top`; a malformed
    /// id also falls back to `Top`.
    pub fn from_wire(raw: Option<&str>) -> Self {
        match raw {
            None => Anchor::Top,
            Some(s) => s
                .parse::<Uuid>()
                .map(Anchor::AfterEntry)
                .unwrap_or(Anchor::Top),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    pub text: String,
    pub anchor: Anchor,
}

/// A selection resolved to a text snapshot plus the entry ids it came from,
/// once, at invocation time — no index ranges to re-resolve later.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Selection {
    pub entry_ids: Vec<Uuid>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    pub ts: SystemTime,
}

impl Turn {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, text: text.into(), ts: SystemTime::now() }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self { role: Role::Assistant, text: text.into(), ts: SystemTime::now() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LLMThread {
    pub id: Uuid,
    pub plugin_id: String,
    pub plugin_name: String,
    pub anchor: Anchor,
    pub selection: Selection,
    pub turns: Vec<Turn>,
    pub provider: String,
    pub model: String,
}

impl LLMThread {
    /// The prompt to (re)send: the first user turn's text.
    pub fn prompt(&self) -> &str {
        self.turns
            .iter()
            .find(|t| t.role == Role::User)
            .map(|t| t.text.as_str())
            .unwrap_or("")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub started_at: SystemTime,
    pub title: String,
    pub status: SessionStatus,
    pub entries: Vec<TranscriptEntry>,
    pub notes: Vec<Note>,
    pub threads: Vec<LLMThread>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            id: Uuid::new_v4(),
            started_at: SystemTime::now(),
            title: default_title(),
            status: SessionStatus::Idle,
            entries: Vec::new(),
            notes: Vec::new(),
            threads: Vec::new(),
        }
    }
}

/// A date-based default title, e.g. `Session 2026-07-06 14:32`.
fn default_title() -> String {
    use chrono::Local;
    format!("Session {}", Local::now().format("%Y-%m-%d %H:%M"))
}

// ─── mutations ─────────────────────────────────────────────────────────────

/// Every change to a session is one of these. Serializable so Phase 4 can
/// journal them verbatim.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Mutation {
    UpsertEntry(TranscriptEntry),
    EditEntry { id: Uuid, text: String },
    AddNote(Note),
    UpdateNote { id: Uuid, text: String },
    DeleteNote { id: Uuid },
    MoveNote { id: Uuid, anchor: Anchor },
    AddThread(LLMThread),
    AppendTurns { thread_id: Uuid, turns: Vec<Turn> },
    SetStatus(SessionStatus),
    Reset,
}

/// Apply `mutation` to `session`, returning the event to broadcast — or `None`
/// when the mutation changed nothing (e.g. a late provisional after a confirmed
/// entry, or an edit to a missing id).
pub fn apply(session: &mut Session, mutation: Mutation) -> Option<SessionEvent> {
    match mutation {
        Mutation::UpsertEntry(incoming) => {
            // A late provisional arriving after the confirmed entry is dropped
            // by `upsert_entry`; detect that here so we don't emit a no-op.
            let ignored = session.entries.iter().any(|e| {
                e.utterance_id == incoming.utterance_id
                    && e.state == EntryState::Confirmed
                    && incoming.state == EntryState::Provisional
            });
            if ignored {
                return None;
            }
            let id = incoming.utterance_id;
            upsert_entry(&mut session.entries, incoming);
            let entry = session.entries.iter().find(|e| e.utterance_id == id)?;
            Some(SessionEvent::EntryUpserted { entry: EntryDto::from(entry) })
        }
        Mutation::EditEntry { id, text } => {
            let entry = session.entries.iter_mut().find(|e| e.utterance_id == id)?;
            entry.text = text.clone();
            Some(SessionEvent::EntryEdited { id: id.to_string(), text })
        }
        Mutation::AddNote(note) => {
            let dto = NoteDto::from(&note);
            session.notes.push(note);
            Some(SessionEvent::NoteUpserted { note: dto })
        }
        Mutation::UpdateNote { id, text } => {
            let note = session.notes.iter_mut().find(|n| n.id == id)?;
            note.text = text;
            Some(SessionEvent::NoteUpserted { note: NoteDto::from(&*note) })
        }
        Mutation::DeleteNote { id } => {
            let before = session.notes.len();
            session.notes.retain(|n| n.id != id);
            if session.notes.len() == before {
                return None;
            }
            Some(SessionEvent::NoteDeleted { id: id.to_string() })
        }
        Mutation::MoveNote { id, anchor } => {
            let note = session.notes.iter_mut().find(|n| n.id == id)?;
            note.anchor = anchor;
            Some(SessionEvent::NoteUpserted { note: NoteDto::from(&*note) })
        }
        Mutation::AddThread(thread) => {
            let dto = ThreadDto::from(&thread);
            session.threads.push(thread);
            Some(SessionEvent::ThreadUpserted { thread: dto })
        }
        Mutation::AppendTurns { thread_id, turns } => {
            let thread = session.threads.iter_mut().find(|t| t.id == thread_id)?;
            thread.turns.extend(turns);
            Some(SessionEvent::ThreadUpserted { thread: ThreadDto::from(&*thread) })
        }
        Mutation::SetStatus(status) => {
            session.status = status;
            Some(SessionEvent::StatusChanged { status: status.wire().to_string() })
        }
        Mutation::Reset => {
            *session = Session::new();
            Some(SessionEvent::SessionReplaced { session: SessionSnapshotDto::from(&*session) })
        }
    }
}

// ─── export rendering ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Txt,
    Md,
}

/// Pure export renderer. Notes are interleaved by anchor: `Top` notes lead,
/// each `AfterEntry` note follows its entry.
pub fn render(session: &Session, format: Format) -> String {
    match format {
        Format::Txt => render_txt(session),
        Format::Md => render_md(session),
    }
}

fn notes_at<'a>(session: &'a Session, anchor: &Anchor) -> impl Iterator<Item = &'a Note> {
    let anchor = anchor.clone();
    session
        .notes
        .iter()
        .filter(move |n| n.anchor == anchor && !n.text.is_empty())
}

fn render_txt(session: &Session) -> String {
    let mut out = String::new();
    for note in notes_at(session, &Anchor::Top) {
        out.push_str(&format!("[note] {}\n", note.text));
    }
    for entry in &session.entries {
        out.push_str(&format_line(entry));
        for note in notes_at(session, &Anchor::AfterEntry(entry.utterance_id)) {
            out.push_str(&format!("[note] {}\n", note.text));
        }
    }
    out
}

fn render_md(session: &Session) -> String {
    let mut out = format!("# {}\n\n", session.title);
    for note in notes_at(session, &Anchor::Top) {
        out.push_str(&format!("> {}\n\n", note.text));
    }
    for entry in &session.entries {
        out.push_str(&format!("**{}:** {}\n\n", entry.speaker, entry.text));
        for note in notes_at(session, &Anchor::AfterEntry(entry.utterance_id)) {
            out.push_str(&format!("> {}\n\n", note.text));
        }
    }
    out
}

// ─── wire DTOs & events ────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct EntryDto {
    pub utterance_id: String,
    pub speaker: String,
    pub text: String,
    pub state: String,
    pub timestamp_ms: u64,
}

impl From<&TranscriptEntry> for EntryDto {
    fn from(e: &TranscriptEntry) -> Self {
        use std::time::UNIX_EPOCH;
        Self {
            utterance_id: e.utterance_id.to_string(),
            speaker: e.speaker.to_string(),
            text: e.text.clone(),
            state: match e.state {
                EntryState::Provisional => "provisional".to_string(),
                EntryState::Confirmed => "confirmed".to_string(),
            },
            timestamp_ms: e
                .timestamp
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct NoteDto {
    pub id: String,
    pub text: String,
    /// `None` = anchored to the top; otherwise the entry id it follows.
    pub anchor: Option<String>,
}

impl From<&Note> for NoteDto {
    fn from(n: &Note) -> Self {
        Self { id: n.id.to_string(), text: n.text.clone(), anchor: n.anchor.to_wire() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectionDto {
    pub entry_ids: Vec<String>,
    pub text: String,
}

impl From<&Selection> for SelectionDto {
    fn from(s: &Selection) -> Self {
        Self {
            entry_ids: s.entry_ids.iter().map(|id| id.to_string()).collect(),
            text: s.text.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnDto {
    pub role: String,
    pub text: String,
    pub ts_ms: u64,
}

impl From<&Turn> for TurnDto {
    fn from(t: &Turn) -> Self {
        use std::time::UNIX_EPOCH;
        Self {
            role: match t.role {
                Role::User => "user".to_string(),
                Role::Assistant => "assistant".to_string(),
            },
            text: t.text.clone(),
            ts_ms: t.ts.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadDto {
    pub id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub anchor: Option<String>,
    pub selection: SelectionDto,
    pub turns: Vec<TurnDto>,
    pub provider: String,
    pub model: String,
}

impl From<&LLMThread> for ThreadDto {
    fn from(t: &LLMThread) -> Self {
        Self {
            id: t.id.to_string(),
            plugin_id: t.plugin_id.clone(),
            plugin_name: t.plugin_name.clone(),
            anchor: t.anchor.to_wire(),
            selection: SelectionDto::from(&t.selection),
            turns: t.turns.iter().map(TurnDto::from).collect(),
            provider: t.provider.clone(),
            model: t.model.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshotDto {
    pub id: String,
    pub title: String,
    pub status: String,
    pub entries: Vec<EntryDto>,
    pub notes: Vec<NoteDto>,
    pub threads: Vec<ThreadDto>,
}

impl From<&Session> for SessionSnapshotDto {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id.to_string(),
            title: s.title.clone(),
            status: s.status.wire().to_string(),
            entries: s.entries.iter().map(EntryDto::from).collect(),
            notes: s.notes.iter().map(NoteDto::from).collect(),
            threads: s.threads.iter().map(ThreadDto::from).collect(),
        }
    }
}

/// The single backend→frontend event stream (`"session-event"`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SessionEvent {
    EntryUpserted { entry: EntryDto },
    EntryEdited { id: String, text: String },
    NoteUpserted { note: NoteDto },
    NoteDeleted { id: String },
    /// Placeholder emitted when a streaming LLM call begins; the thread has
    /// only a user turn at this point. The frontend enters streaming state.
    ThreadStarted { thread: ThreadDto },
    /// A streaming text chunk from an in-flight LLM call.
    ThreadDelta { thread_id: String, delta: String },
    /// The LLM call failed. The placeholder thread stays in the session but
    /// streaming stops.
    ThreadError { thread_id: String, error: String },
    /// Final, complete thread — emitted via `Mutation::AddThread` /
    /// `Mutation::AppendTurns` after streaming finishes.
    ThreadUpserted { thread: ThreadDto },
    StatusChanged { status: String },
    AudioStatus { status: String },
    SessionReplaced { session: SessionSnapshotDto },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Speaker;

    fn entry(text: &str, state: EntryState) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::You,
            text: text.to_string(),
            state,
            timestamp: SystemTime::now(),
        }
    }

    #[test]
    fn upsert_appends_then_updates() {
        let mut s = Session::new();
        let mut e = entry("hi", EntryState::Provisional);
        let id = e.utterance_id;
        let ev = apply(&mut s, Mutation::UpsertEntry(e.clone()));
        assert!(matches!(ev, Some(SessionEvent::EntryUpserted { .. })));
        assert_eq!(s.entries.len(), 1);

        e.text = "hi there".into();
        e.state = EntryState::Confirmed;
        apply(&mut s, Mutation::UpsertEntry(e));
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].text, "hi there");
        assert_eq!(s.entries[0].utterance_id, id);
    }

    #[test]
    fn late_provisional_after_confirmed_emits_nothing() {
        let mut s = Session::new();
        let mut e = entry("hello", EntryState::Confirmed);
        apply(&mut s, Mutation::UpsertEntry(e.clone()));
        e.state = EntryState::Provisional;
        e.text = "stale".into();
        let ev = apply(&mut s, Mutation::UpsertEntry(e));
        assert!(ev.is_none());
        assert_eq!(s.entries[0].text, "hello");
    }

    #[test]
    fn edit_missing_entry_is_noop() {
        let mut s = Session::new();
        let ev = apply(&mut s, Mutation::EditEntry { id: Uuid::new_v4(), text: "x".into() });
        assert!(ev.is_none());
    }

    #[test]
    fn edit_entry_updates_text() {
        let mut s = Session::new();
        let e = entry("orig", EntryState::Confirmed);
        let id = e.utterance_id;
        apply(&mut s, Mutation::UpsertEntry(e));
        let ev = apply(&mut s, Mutation::EditEntry { id, text: "edited".into() });
        assert!(matches!(ev, Some(SessionEvent::EntryEdited { .. })));
        assert_eq!(s.entries[0].text, "edited");
    }

    #[test]
    fn note_lifecycle() {
        let mut s = Session::new();
        let e = entry("line", EntryState::Confirmed);
        let entry_id = e.utterance_id;
        apply(&mut s, Mutation::UpsertEntry(e));

        let note_id = Uuid::new_v4();
        apply(
            &mut s,
            Mutation::AddNote(Note { id: note_id, text: "n".into(), anchor: Anchor::Top }),
        );
        assert_eq!(s.notes.len(), 1);

        apply(&mut s, Mutation::UpdateNote { id: note_id, text: "n2".into() });
        assert_eq!(s.notes[0].text, "n2");

        apply(
            &mut s,
            Mutation::MoveNote { id: note_id, anchor: Anchor::AfterEntry(entry_id) },
        );
        assert_eq!(s.notes[0].anchor, Anchor::AfterEntry(entry_id));

        let ev = apply(&mut s, Mutation::DeleteNote { id: note_id });
        assert!(matches!(ev, Some(SessionEvent::NoteDeleted { .. })));
        assert!(s.notes.is_empty());

        // Deleting again is a no-op.
        assert!(apply(&mut s, Mutation::DeleteNote { id: note_id }).is_none());
    }

    #[test]
    fn thread_add_then_append_turns() {
        let mut s = Session::new();
        let tid = Uuid::new_v4();
        let thread = LLMThread {
            id: tid,
            plugin_id: "summarize".into(),
            plugin_name: "Summarize".into(),
            anchor: Anchor::Top,
            selection: Selection { entry_ids: vec![], text: "x".into() },
            turns: vec![Turn::user("p"), Turn::assistant("r")],
            provider: "anthropic".into(),
            model: "claude".into(),
        };
        apply(&mut s, Mutation::AddThread(thread));
        assert_eq!(s.threads.len(), 1);
        assert_eq!(s.threads[0].prompt(), "p");

        apply(
            &mut s,
            Mutation::AppendTurns {
                thread_id: tid,
                turns: vec![Turn::user("p"), Turn::assistant("r2")],
            },
        );
        assert_eq!(s.threads[0].turns.len(), 4);
    }

    #[test]
    fn reset_clears_and_replaces() {
        let mut s = Session::new();
        apply(&mut s, Mutation::UpsertEntry(entry("a", EntryState::Confirmed)));
        let ev = apply(&mut s, Mutation::Reset);
        assert!(matches!(ev, Some(SessionEvent::SessionReplaced { .. })));
        assert!(s.entries.is_empty());
        assert_eq!(s.status, SessionStatus::Idle);
    }

    #[test]
    fn status_change_emits_wire_string() {
        let mut s = Session::new();
        let ev = apply(&mut s, Mutation::SetStatus(SessionStatus::Recording));
        match ev {
            Some(SessionEvent::StatusChanged { status }) => assert_eq!(status, "recording"),
            _ => panic!("expected status-changed"),
        }
    }

    #[test]
    fn anchor_wire_roundtrip() {
        let id = Uuid::new_v4();
        assert_eq!(Anchor::from_wire(None), Anchor::Top);
        assert_eq!(
            Anchor::from_wire(Some(&id.to_string())),
            Anchor::AfterEntry(id)
        );
        assert_eq!(Anchor::from_wire(Some("not-a-uuid")), Anchor::Top);
    }

    // ─── render golden tests ───────────────────────────────────────────────

    fn fixed_entry(text: &str) -> TranscriptEntry {
        use std::time::{Duration, UNIX_EPOCH};
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::You,
            text: text.to_string(),
            state: EntryState::Confirmed,
            timestamp: UNIX_EPOCH + Duration::from_secs(1_705_328_121),
        }
    }

    #[test]
    fn render_txt_interleaves_notes_by_anchor() {
        let mut s = Session::new();
        let e1 = fixed_entry("first");
        let e2 = fixed_entry("second");
        let (id1, id2) = (e1.utterance_id, e2.utterance_id);
        s.entries.push(e1);
        s.entries.push(e2);
        s.notes.push(Note { id: Uuid::new_v4(), text: "top note".into(), anchor: Anchor::Top });
        s.notes.push(Note {
            id: Uuid::new_v4(),
            text: "after first".into(),
            anchor: Anchor::AfterEntry(id1),
        });
        // Empty notes are skipped.
        s.notes.push(Note {
            id: Uuid::new_v4(),
            text: "".into(),
            anchor: Anchor::AfterEntry(id2),
        });

        let out = render(&s, Format::Txt);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "[note] top note");
        assert!(lines[1].contains("You: first"));
        assert_eq!(lines[2], "[note] after first");
        assert!(lines[3].contains("You: second"));
        assert_eq!(lines.len(), 4, "empty note must not render a line");
    }

    #[test]
    fn render_txt_empty_session_is_empty() {
        let s = Session::new();
        assert_eq!(render(&s, Format::Txt), "");
    }
}
