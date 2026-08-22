//! The session aggregate: the one domain object the backend owns.
//!
//! A [`Session`] holds one ordered list of items — transcript entries and
//! notes interleaved, position is the display order — plus the LLM threads
//! for one recording. It is mutated in exactly one place — [`apply`] — which
//! takes a [`Mutation`] and returns the [`SessionEvent`]s the frontend should
//! see (empty when the mutation was a no-op). This keeps the write path
//! single-threaded-in-spirit and makes the whole model unit-testable without
//! Tauri, HTTP, or the filesystem.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::transcript::{format_line, EntryState, TranscriptEntry};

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

/// A position in the item list: threads anchor here, and insert/move
/// mutations use it as their "after" argument. Always an item id, never an
/// index, so edits and reordering can't silently misplace anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// Before all items.
    Top,
    /// Immediately after the item with this id.
    AfterItem(Uuid),
}

impl Anchor {
    /// Wire form: `None` for `Top`, `Some(id)` for `AfterItem`.
    pub fn to_wire(&self) -> Option<String> {
        match self {
            Anchor::Top => None,
            Anchor::AfterItem(id) => Some(id.to_string()),
        }
    }

    /// Parse the wire form back into an `Anchor`. `None` → `Top`; a malformed
    /// id also falls back to `Top`.
    pub fn from_wire(raw: Option<&str>) -> Self {
        match raw {
            None => Anchor::Top,
            Some(s) => s
                .parse::<Uuid>()
                .map(Anchor::AfterItem)
                .unwrap_or(Anchor::Top),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteItem {
    pub id: Uuid,
    pub text: String,
}

/// One row of the session: a transcript entry (pipeline-created) or a note
/// (user-created). Position in `Session::items` is the display order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Transcript(TranscriptEntry),
    Note(NoteItem),
}

impl Item {
    pub fn id(&self) -> Uuid {
        match self {
            Item::Transcript(e) => e.utterance_id,
            Item::Note(n) => n.id,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Item::Transcript(e) => &e.text,
            Item::Note(n) => &n.text,
        }
    }

    pub fn set_text(&mut self, text: String) {
        match self {
            Item::Transcript(e) => e.text = text,
            Item::Note(n) => n.text = text,
        }
    }
}

/// A selection resolved to a text snapshot plus the item ids it came from,
/// once, at invocation time — no index ranges to re-resolve later. Ids may
/// point at transcript items or notes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Selection {
    pub item_ids: Vec<Uuid>,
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
    pub items: Vec<Item>,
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
            items: Vec::new(),
            threads: Vec::new(),
        }
    }

    /// The transcript entries, in order (notes filtered out).
    pub fn transcript_entries(&self) -> impl Iterator<Item = &TranscriptEntry> {
        self.items.iter().filter_map(|i| match i {
            Item::Transcript(e) => Some(e),
            Item::Note(_) => None,
        })
    }
}

/// A date-based default title, e.g. `Session 2026-07-06 14:32`.
fn default_title() -> String {
    use chrono::Local;
    format!("Session {}", Local::now().format("%Y-%m-%d %H:%M"))
}

// ─── mutations ─────────────────────────────────────────────────────────────

/// Every change to a session is one of these. Serializable so the store can
/// journal them verbatim.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Mutation {
    /// Pipeline-only: update the transcript item in place, or append at end.
    UpsertTranscript(TranscriptEntry),
    AddNote { id: Uuid, text: String, after: Anchor },
    EditItem { id: Uuid, text: String },
    DeleteItem { id: Uuid },
    MoveItem { id: Uuid, after: Anchor },
    AddThread(LLMThread),
    AppendTurns { thread_id: Uuid, turns: Vec<Turn> },
    DeleteThread { id: Uuid },
    SetStatus(SessionStatus),
    Reset,
}

/// Index just past the anchor position: 0 for `Top`, after the anchored item
/// otherwise. A missing anchor id falls back to the end of the list.
fn insert_index(items: &[Item], after: &Anchor) -> usize {
    match after {
        Anchor::Top => 0,
        Anchor::AfterItem(id) => items
            .iter()
            .position(|i| i.id() == *id)
            .map(|i| i + 1)
            .unwrap_or(items.len()),
    }
}

/// Apply `mutation` to `session`, returning the events to broadcast — empty
/// when the mutation changed nothing (e.g. a late provisional after a
/// confirmed entry, or an edit to a missing id).
pub fn apply(session: &mut Session, mutation: Mutation) -> Vec<SessionEvent> {
    match mutation {
        Mutation::UpsertTranscript(incoming) => {
            // A confirmed result with no text means nothing was said (a below-
            // confidence Apple result, or a no-speech segment): it clears any
            // preview for that utterance rather than leaving a blank line.
            let empty_confirmed =
                incoming.state == EntryState::Confirmed && incoming.text.trim().is_empty();
            let pos = session.items.iter().position(|i| {
                matches!(i, Item::Transcript(e) if e.utterance_id == incoming.utterance_id)
            });
            match pos {
                Some(idx) => {
                    let Item::Transcript(e) = &mut session.items[idx] else { unreachable!() };
                    // A late provisional arriving after the confirmed entry
                    // must not overwrite it (and must not emit a no-op).
                    if e.state == EntryState::Confirmed
                        && incoming.state == EntryState::Provisional
                    {
                        return vec![];
                    }
                    if empty_confirmed {
                        session.items.remove(idx);
                        return vec![SessionEvent::ItemDeleted { id: incoming.utterance_id.to_string() }];
                    }
                    e.text = incoming.text;
                    e.state = incoming.state;
                    let dto = ItemDto::from(&Item::Transcript(e.clone()));
                    vec![SessionEvent::ItemUpserted { item: dto }]
                }
                None => {
                    // Nothing on screen and nothing to say → no entry at all.
                    if empty_confirmed {
                        return vec![];
                    }
                    let item = Item::Transcript(incoming);
                    let dto = ItemDto::from(&item);
                    session.items.push(item);
                    vec![SessionEvent::ItemUpserted { item: dto }]
                }
            }
        }
        Mutation::AddNote { id, text, after } => {
            let idx = insert_index(&session.items, &after);
            let item = Item::Note(NoteItem { id, text });
            let dto = ItemDto::from(&item);
            session.items.insert(idx, item);
            vec![SessionEvent::ItemInserted { item: dto, after: after.to_wire() }]
        }
        Mutation::EditItem { id, text } => {
            let Some(item) = session.items.iter_mut().find(|i| i.id() == id) else {
                return vec![];
            };
            item.set_text(text);
            vec![SessionEvent::ItemUpserted { item: ItemDto::from(&*item) }]
        }
        Mutation::DeleteItem { id } => {
            let Some(idx) = session.items.iter().position(|i| i.id() == id) else {
                return vec![];
            };
            let predecessor = (idx > 0).then(|| session.items[idx - 1].id());
            session.items.remove(idx);
            let mut events = vec![SessionEvent::ItemDeleted { id: id.to_string() }];
            if let Some(pred_id) = predecessor {
                // Re-anchor threads to the predecessor.
                for thread in &mut session.threads {
                    if thread.anchor == Anchor::AfterItem(id) {
                        thread.anchor = Anchor::AfterItem(pred_id);
                        events.push(SessionEvent::ThreadUpserted { thread: ThreadDto::from(&*thread) });
                    }
                }
            } else {
                // No predecessor: delete threads rather than orphan them at Top.
                let mut i = 0;
                while i < session.threads.len() {
                    if session.threads[i].anchor == Anchor::AfterItem(id) {
                        let tid = session.threads[i].id.to_string();
                        session.threads.remove(i);
                        events.push(SessionEvent::ThreadDeleted { id: tid });
                    } else {
                        i += 1;
                    }
                }
            }
            events
        }
        Mutation::MoveItem { id, after } => {
            let Some(idx) = session.items.iter().position(|i| i.id() == id) else {
                return vec![];
            };
            let item = session.items.remove(idx);
            let new_idx = insert_index(&session.items, &after);
            session.items.insert(new_idx, item);
            vec![SessionEvent::ItemMoved { id: id.to_string(), after: after.to_wire() }]
        }
        Mutation::AddThread(thread) => {
            let dto = ThreadDto::from(&thread);
            session.threads.push(thread);
            vec![SessionEvent::ThreadUpserted { thread: dto }]
        }
        Mutation::AppendTurns { thread_id, turns } => {
            let Some(thread) = session.threads.iter_mut().find(|t| t.id == thread_id) else {
                return vec![];
            };
            thread.turns.extend(turns);
            vec![SessionEvent::ThreadUpserted { thread: ThreadDto::from(&*thread) }]
        }
        Mutation::DeleteThread { id } => {
            let Some(idx) = session.threads.iter().position(|t| t.id == id) else {
                return vec![];
            };
            session.threads.remove(idx);
            vec![SessionEvent::ThreadDeleted { id: id.to_string() }]
        }
        Mutation::SetStatus(status) => {
            session.status = status;
            vec![SessionEvent::StatusChanged { status: status.wire().to_string() }]
        }
        Mutation::Reset => {
            *session = Session::new();
            vec![SessionEvent::SessionReplaced { session: SessionSnapshotDto::from(&*session) }]
        }
    }
}

// ─── export rendering ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Txt,
    Md,
}

/// Pure export renderer: one ordered walk over the items. Empty notes are
/// skipped.
pub fn render(session: &Session, format: Format) -> String {
    match format {
        Format::Txt => render_txt(session),
        Format::Md => render_md(session),
    }
}

/// A paragraph break is inserted in file-mode exports between two consecutive
/// transcript entries whose source-audio offsets are more than this far apart,
/// mirroring how a natural pause groups speech into paragraphs.
const PARAGRAPH_GAP_MS: u64 = 2000;

/// Whether a paragraph break belongs between two consecutive transcript entries.
/// Only file-mode entries (both carrying a `source_offset_ms`) qualify; live
/// entries never trigger one.
fn paragraph_break(prev_offset: Option<u64>, cur_offset: Option<u64>) -> bool {
    match (prev_offset, cur_offset) {
        (Some(prev), Some(cur)) => cur.saturating_sub(prev) > PARAGRAPH_GAP_MS,
        _ => false,
    }
}

fn render_txt(session: &Session) -> String {
    let mut out = String::new();
    let mut prev_offset: Option<u64> = None;
    for item in &session.items {
        match item {
            Item::Transcript(e) => {
                if paragraph_break(prev_offset, e.source_offset_ms) {
                    out.push('\n');
                }
                out.push_str(&format_line(e));
                prev_offset = e.source_offset_ms;
            }
            Item::Note(n) if !n.text.is_empty() => {
                out.push_str(&format!("[note] {}\n", n.text));
                prev_offset = None;
            }
            Item::Note(_) => {}
        }
    }
    out
}

fn render_md(session: &Session) -> String {
    let mut out = format!("# {}\n\n", session.title);
    let mut prev_offset: Option<u64> = None;
    for item in &session.items {
        match item {
            Item::Transcript(e) => {
                // Entries already end in a blank line; an extra one widens the gap
                // into a visible paragraph break.
                if paragraph_break(prev_offset, e.source_offset_ms) {
                    out.push('\n');
                }
                out.push_str(&render_md_entry(e));
                prev_offset = e.source_offset_ms;
            }
            Item::Note(n) if !n.text.is_empty() => {
                out.push_str(&format!("> {}\n\n", n.text));
                prev_offset = None;
            }
            Item::Note(_) => {}
        }
    }
    out
}

/// Render one transcript entry as a Markdown paragraph. File entries
/// (`source_offset_ms` set, `Speaker::File`) render as `[m:ss] text` with no
/// speaker prefix; live entries keep the `**Speaker:** text` form.
fn render_md_entry(e: &TranscriptEntry) -> String {
    use crate::transcript::{format_offset, Speaker};
    match (e.source_offset_ms, e.speaker) {
        (Some(ms), Speaker::File) => format!("[{}] {}\n\n", format_offset(ms), e.text),
        (Some(ms), speaker) => format!("[{}] **{}:** {}\n\n", format_offset(ms), speaker, e.text),
        (None, speaker) => format!("**{}:** {}\n\n", speaker, e.text),
    }
}

// ─── wire DTOs & events ────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemDto {
    Transcript {
        id: String,
        text: String,
        speaker: String,
        state: String,
        timestamp_ms: u64,
    },
    Note {
        id: String,
        text: String,
    },
}

impl From<&Item> for ItemDto {
    fn from(item: &Item) -> Self {
        use std::time::UNIX_EPOCH;
        match item {
            Item::Transcript(e) => ItemDto::Transcript {
                id: e.utterance_id.to_string(),
                text: e.text.clone(),
                speaker: e.speaker.to_string(),
                state: match e.state {
                    EntryState::Provisional => "provisional".to_string(),
                    EntryState::Confirmed => "confirmed".to_string(),
                },
                timestamp_ms: e
                    .timestamp
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            },
            Item::Note(n) => ItemDto::Note { id: n.id.to_string(), text: n.text.clone() },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectionDto {
    pub item_ids: Vec<String>,
    pub text: String,
}

impl From<&Selection> for SelectionDto {
    fn from(s: &Selection) -> Self {
        Self {
            item_ids: s.item_ids.iter().map(|id| id.to_string()).collect(),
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

/// One file-transcription queue row, projected for the frontend. Mirrors the
/// service's internal `FileJob`; `status` is the discriminant and the optional
/// fields carry the payload for whichever status is active (`stage`/`progress`
/// for `running`, `output` for `done`, `error` for `failed`). `stage` labels
/// which pass a running file is in (`loading` | `segmenting` | `transcribing`).
#[derive(Debug, Clone, Serialize)]
pub struct FileJobDto {
    pub index: usize,
    pub path: String,
    pub name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One entry in the watched-folder activity log, projected for the frontend.
/// Mirrors [`FileJobDto`] but keyed by source `path` (the watcher has no stable
/// queue index — files arrive over time) and tagged with `rule_id` so the UI can
/// nest it under its owning rule. `status` is `queued` | `running` | `done` |
/// `failed`; the optional fields carry the payload for the active status
/// (`progress` for `running`, `output` for `done`, `error` for `failed`).
#[derive(Debug, Clone, Serialize)]
pub struct WatchEntryDto {
    /// The watch rule that produced this entry.
    pub rule_id: String,
    pub path: String,
    pub name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One watch rule and its activity, for initial UI hydration. Live changes to
/// `entries` arrive as [`SessionEvent::WatchEntryUpdate`] (routed by `rule_id`).
#[derive(Debug, Clone, Serialize)]
pub struct WatchRuleDto {
    pub id: String,
    pub name: String,
    pub input: String,
    pub output: String,
    pub format: String,
    pub enabled: bool,
    /// This rule's activity log, most-recent-first (bounded).
    pub entries: Vec<WatchEntryDto>,
}

/// The full watched-folder state, for initial UI hydration: the user's rules,
/// each carrying its own activity log.
#[derive(Debug, Clone, Serialize)]
pub struct FolderWatchDto {
    pub rules: Vec<WatchRuleDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshotDto {
    pub id: String,
    pub title: String,
    pub status: String,
    pub items: Vec<ItemDto>,
    pub threads: Vec<ThreadDto>,
}

impl From<&Session> for SessionSnapshotDto {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id.to_string(),
            title: s.title.clone(),
            status: s.status.wire().to_string(),
            items: s.items.iter().map(ItemDto::from).collect(),
            threads: s.threads.iter().map(ThreadDto::from).collect(),
        }
    }
}

/// The single backend→frontend event stream (`"session-event"`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SessionEvent {
    /// In-place update, or append-at-end when the id is new (transcript upserts).
    ItemUpserted { item: ItemDto },
    /// New item at an explicit position. `after`: `None` = top, `Some(id)` =
    /// after that item.
    ItemInserted { item: ItemDto, after: Option<String> },
    ItemMoved { id: String, after: Option<String> },
    ItemDeleted { id: String },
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
    ThreadDeleted { id: String },
    StatusChanged { status: String },
    AudioStatus { status: String },
    SessionReplaced { session: SessionSnapshotDto },
    /// A file-transcription queue row changed (queued → running → done/failed/
    /// cancelled, or a progress tick). The frontend replaces the row at `index`.
    FileJobUpdate { job: FileJobDto },
    /// Every file in the batch reached a terminal status; the queue is idle.
    FileBatchDone,
    /// A watched-folder activity-log entry changed (a file was picked up,
    /// progressed, or finished). The frontend upserts it into the log by `path`.
    WatchEntryUpdate { entry: WatchEntryDto },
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
            source_offset_ms: None,
        }
    }

    fn add_note(s: &mut Session, text: &str, after: Anchor) -> Uuid {
        let id = Uuid::new_v4();
        apply(s, Mutation::AddNote { id, text: text.into(), after });
        id
    }

    fn item_ids(s: &Session) -> Vec<Uuid> {
        s.items.iter().map(|i| i.id()).collect()
    }

    #[test]
    fn upsert_appends_then_updates() {
        let mut s = Session::new();
        let mut e = entry("hi", EntryState::Provisional);
        let id = e.utterance_id;
        let ev = apply(&mut s, Mutation::UpsertTranscript(e.clone()));
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemUpserted { .. }]));
        assert_eq!(s.items.len(), 1);

        e.text = "hi there".into();
        e.state = EntryState::Confirmed;
        apply(&mut s, Mutation::UpsertTranscript(e));
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].text(), "hi there");
        assert_eq!(s.items[0].id(), id);
    }

    #[test]
    fn upsert_preserves_order_and_updates_in_place() {
        let mut s = Session::new();
        let e1 = entry("first", EntryState::Confirmed);
        let mut e2 = entry("second", EntryState::Confirmed);
        let e3 = entry("third", EntryState::Confirmed);
        let (id1, id2, id3) = (e1.utterance_id, e2.utterance_id, e3.utterance_id);
        apply(&mut s, Mutation::UpsertTranscript(e1));
        apply(&mut s, Mutation::UpsertTranscript(e2.clone()));
        apply(&mut s, Mutation::UpsertTranscript(e3));
        e2.text = "second updated".into();
        apply(&mut s, Mutation::UpsertTranscript(e2));
        assert_eq!(item_ids(&s), vec![id1, id2, id3]);
        assert_eq!(s.items[1].text(), "second updated");
    }

    #[test]
    fn late_provisional_after_confirmed_emits_nothing() {
        let mut s = Session::new();
        let mut e = entry("hello", EntryState::Confirmed);
        apply(&mut s, Mutation::UpsertTranscript(e.clone()));
        e.state = EntryState::Provisional;
        e.text = "stale".into();
        let ev = apply(&mut s, Mutation::UpsertTranscript(e));
        assert!(ev.is_empty());
        assert_eq!(s.items[0].text(), "hello");
    }

    #[test]
    fn empty_confirmed_clears_preview() {
        let mut s = Session::new();
        let mut e = entry("umm", EntryState::Provisional);
        apply(&mut s, Mutation::UpsertTranscript(e.clone()));
        assert_eq!(s.items.len(), 1);

        // A below-confidence final arrives as an empty confirmed for the same id:
        // the preview is removed, not blanked.
        e.state = EntryState::Confirmed;
        e.text = String::new();
        let ev = apply(&mut s, Mutation::UpsertTranscript(e.clone()));
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemDeleted { id }] if *id == e.utterance_id.to_string()));
        assert!(s.items.is_empty());
    }

    #[test]
    fn empty_confirmed_without_preview_is_noop() {
        let mut s = Session::new();
        let e = entry("", EntryState::Confirmed);
        let ev = apply(&mut s, Mutation::UpsertTranscript(e));
        assert!(ev.is_empty());
        assert!(s.items.is_empty());
    }

    #[test]
    fn edit_missing_item_is_noop() {
        let mut s = Session::new();
        let ev = apply(&mut s, Mutation::EditItem { id: Uuid::new_v4(), text: "x".into() });
        assert!(ev.is_empty());
    }

    #[test]
    fn edit_item_updates_text_of_either_kind() {
        let mut s = Session::new();
        let e = entry("orig", EntryState::Confirmed);
        let entry_id = e.utterance_id;
        apply(&mut s, Mutation::UpsertTranscript(e));
        let note_id = add_note(&mut s, "note orig", Anchor::Top);

        let ev = apply(&mut s, Mutation::EditItem { id: entry_id, text: "edited".into() });
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemUpserted { .. }]));
        apply(&mut s, Mutation::EditItem { id: note_id, text: "note edited".into() });

        assert_eq!(s.items[0].text(), "note edited");
        assert_eq!(s.items[1].text(), "edited");
    }

    #[test]
    fn add_note_inserts_after_item() {
        let mut s = Session::new();
        let e1 = entry("a", EntryState::Confirmed);
        let e2 = entry("b", EntryState::Confirmed);
        let (id1, id2) = (e1.utterance_id, e2.utterance_id);
        apply(&mut s, Mutation::UpsertTranscript(e1));
        apply(&mut s, Mutation::UpsertTranscript(e2));

        let top = add_note(&mut s, "top", Anchor::Top);
        let mid = add_note(&mut s, "mid", Anchor::AfterItem(id1));
        // Missing anchor id falls back to the end.
        let tail = add_note(&mut s, "tail", Anchor::AfterItem(Uuid::new_v4()));

        assert_eq!(item_ids(&s), vec![top, id1, mid, id2, tail]);
    }

    #[test]
    fn add_note_event_carries_position() {
        let mut s = Session::new();
        let e = entry("a", EntryState::Confirmed);
        let id = e.utterance_id;
        apply(&mut s, Mutation::UpsertTranscript(e));
        let ev = apply(
            &mut s,
            Mutation::AddNote { id: Uuid::new_v4(), text: "n".into(), after: Anchor::AfterItem(id) },
        );
        match ev.as_slice() {
            [SessionEvent::ItemInserted { after, .. }] => {
                assert_eq!(after.as_deref(), Some(id.to_string().as_str()));
            }
            other => panic!("expected item-inserted, got {other:?}"),
        }
    }

    #[test]
    fn delete_item_works_on_both_kinds() {
        let mut s = Session::new();
        let e = entry("line", EntryState::Confirmed);
        let entry_id = e.utterance_id;
        apply(&mut s, Mutation::UpsertTranscript(e));
        let note_id = add_note(&mut s, "n", Anchor::AfterItem(entry_id));

        let ev = apply(&mut s, Mutation::DeleteItem { id: note_id });
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemDeleted { .. }]));
        let ev = apply(&mut s, Mutation::DeleteItem { id: entry_id });
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemDeleted { .. }]));
        assert!(s.items.is_empty());

        // Deleting again is a no-op.
        assert!(apply(&mut s, Mutation::DeleteItem { id: note_id }).is_empty());
    }

    #[test]
    fn delete_item_reanchors_threads() {
        let mut s = Session::new();
        let e1 = entry("a", EntryState::Confirmed);
        let e2 = entry("b", EntryState::Confirmed);
        let (id1, id2) = (e1.utterance_id, e2.utterance_id);
        apply(&mut s, Mutation::UpsertTranscript(e1));
        apply(&mut s, Mutation::UpsertTranscript(e2));
        let thread = LLMThread {
            id: Uuid::new_v4(),
            plugin_id: "p".into(),
            plugin_name: "P".into(),
            anchor: Anchor::AfterItem(id2),
            selection: Selection { item_ids: vec![], text: "x".into() },
            turns: vec![Turn::user("q")],
            provider: "anthropic".into(),
            model: "claude".into(),
        };
        apply(&mut s, Mutation::AddThread(thread));

        let ev = apply(&mut s, Mutation::DeleteItem { id: id2 });
        assert!(matches!(
            ev.as_slice(),
            [SessionEvent::ItemDeleted { .. }, SessionEvent::ThreadUpserted { .. }]
        ));
        assert_eq!(s.threads[0].anchor, Anchor::AfterItem(id1));

        // Deleting the first (now only) item deletes threads anchored to it.
        let ev2 = apply(&mut s, Mutation::DeleteItem { id: id1 });
        assert!(matches!(
            ev2.as_slice(),
            [SessionEvent::ItemDeleted { .. }, SessionEvent::ThreadDeleted { .. }]
        ));
        assert!(s.threads.is_empty());
    }

    #[test]
    fn move_item_repositions() {
        let mut s = Session::new();
        let e1 = entry("a", EntryState::Confirmed);
        let e2 = entry("b", EntryState::Confirmed);
        let (id1, id2) = (e1.utterance_id, e2.utterance_id);
        apply(&mut s, Mutation::UpsertTranscript(e1));
        apply(&mut s, Mutation::UpsertTranscript(e2));
        let note_id = add_note(&mut s, "n", Anchor::AfterItem(id2));
        assert_eq!(item_ids(&s), vec![id1, id2, note_id]);

        let ev = apply(&mut s, Mutation::MoveItem { id: note_id, after: Anchor::Top });
        assert!(matches!(ev.as_slice(), [SessionEvent::ItemMoved { .. }]));
        assert_eq!(item_ids(&s), vec![note_id, id1, id2]);

        apply(&mut s, Mutation::MoveItem { id: note_id, after: Anchor::AfterItem(id1) });
        assert_eq!(item_ids(&s), vec![id1, note_id, id2]);

        // Moving a missing id is a no-op.
        assert!(apply(&mut s, Mutation::MoveItem { id: Uuid::new_v4(), after: Anchor::Top })
            .is_empty());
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
            selection: Selection { item_ids: vec![], text: "x".into() },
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
        apply(&mut s, Mutation::UpsertTranscript(entry("a", EntryState::Confirmed)));
        let ev = apply(&mut s, Mutation::Reset);
        assert!(matches!(ev.as_slice(), [SessionEvent::SessionReplaced { .. }]));
        assert!(s.items.is_empty());
        assert_eq!(s.status, SessionStatus::Idle);
    }

    #[test]
    fn status_change_emits_wire_string() {
        let mut s = Session::new();
        let ev = apply(&mut s, Mutation::SetStatus(SessionStatus::Recording));
        match ev.as_slice() {
            [SessionEvent::StatusChanged { status }] => assert_eq!(status, "recording"),
            _ => panic!("expected status-changed"),
        }
    }

    #[test]
    fn anchor_wire_roundtrip() {
        let id = Uuid::new_v4();
        assert_eq!(Anchor::from_wire(None), Anchor::Top);
        assert_eq!(
            Anchor::from_wire(Some(&id.to_string())),
            Anchor::AfterItem(id)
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
            source_offset_ms: None,
        }
    }

    fn file_entry(text: &str, offset_ms: u64) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::File,
            text: text.to_string(),
            state: EntryState::Confirmed,
            timestamp: SystemTime::now(),
            source_offset_ms: Some(offset_ms),
        }
    }

    #[test]
    fn render_txt_follows_item_order() {
        let mut s = Session::new();
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "top note".into() }));
        s.items.push(Item::Transcript(fixed_entry("first")));
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "after first".into() }));
        s.items.push(Item::Transcript(fixed_entry("second")));
        // Empty notes are skipped.
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "".into() }));

        let out = render(&s, Format::Txt);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "[note] top note");
        assert!(lines[1].contains("You: first"));
        assert_eq!(lines[2], "[note] after first");
        assert!(lines[3].contains("You: second"));
        assert_eq!(lines.len(), 4, "empty note must not render a line");
    }

    #[test]
    fn render_md_follows_item_order() {
        let mut s = Session::new();
        s.title = "Test Session".into();
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "top note".into() }));
        s.items.push(Item::Transcript(fixed_entry("first")));
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "after first".into() }));
        s.items.push(Item::Transcript(fixed_entry("second")));
        // Empty notes are skipped.
        s.items.push(Item::Note(NoteItem { id: Uuid::new_v4(), text: "".into() }));

        let out = render(&s, Format::Md);
        assert_eq!(
            out,
            "# Test Session\n\n\
             > top note\n\n\
             **You:** first\n\n\
             > after first\n\n\
             **You:** second\n\n"
        );
    }

    #[test]
    fn render_txt_empty_session_is_empty() {
        let s = Session::new();
        assert_eq!(render(&s, Format::Txt), "");
    }

    #[test]
    fn render_txt_file_mode_uses_offset_and_no_prefix() {
        let mut s = Session::new();
        s.items.push(Item::Transcript(file_entry("first line", 0)));
        s.items.push(Item::Transcript(file_entry("second line", 63_000)));
        s.items.push(Item::Transcript(file_entry("late line", 3_725_000)));

        // Each pair is >2s apart, so a paragraph break (blank line) separates them.
        let out = render(&s, Format::Txt);
        assert_eq!(
            out,
            "[0:00] first line\n\
             \n\
             [1:03] second line\n\
             \n\
             [1:02:05] late line\n"
        );
    }

    #[test]
    fn render_md_file_mode_uses_offset_and_no_prefix() {
        let mut s = Session::new();
        s.title = "Recording.wav".into();
        s.items.push(Item::Transcript(file_entry("first line", 0)));
        s.items.push(Item::Transcript(file_entry("second line", 63_000)));

        // The two entries are >2s apart, so an extra blank line widens the gap.
        let out = render(&s, Format::Md);
        assert_eq!(
            out,
            "# Recording.wav\n\n\
             [0:00] first line\n\n\
             \n\
             [1:03] second line\n\n"
        );
    }

    #[test]
    fn render_txt_paragraph_break_only_past_threshold() {
        let mut s = Session::new();
        // 0.0s, 1.5s (within 2s → same paragraph), 4.0s (>2s later → break).
        s.items.push(Item::Transcript(file_entry("a", 0)));
        s.items.push(Item::Transcript(file_entry("b", 1_500)));
        s.items.push(Item::Transcript(file_entry("c", 4_000)));

        let out = render(&s, Format::Txt);
        assert_eq!(
            out,
            "[0:00] a\n\
             [0:01] b\n\
             \n\
             [0:04] c\n"
        );
    }

    #[test]
    fn render_txt_live_entries_never_break() {
        // Live entries carry no offset, so the paragraph logic never fires even
        // though wall-clock lines look like a big jump.
        let mut s = Session::new();
        s.items.push(Item::Transcript(fixed_entry("first")));
        s.items.push(Item::Transcript(fixed_entry("second")));

        let out = render(&s, Format::Txt);
        assert_eq!(out.lines().filter(|l| l.is_empty()).count(), 0);
    }
}
