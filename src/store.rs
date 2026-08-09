//! SessionStore: persists sessions to <data-dir>/buddy/sessions/<uuid>/
//!
//! Each session directory contains:
//!   session.json  — the latest compacted snapshot
//!   journal.jsonl — append-only log of mutations since the last compact
//!
//! On startup, any session with a non-empty journal was not cleanly compacted
//! (crash recovery). `compact_crashed` replays those journals, marks them Ended,
//! and compacts, so they appear in history as complete sessions.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::session::{apply, Mutation, Session, SessionStatus};
use crate::transcript::EntryState;

// ─── SessionMeta ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub status: String,
    pub started_at_ms: u64,
    pub entry_count: usize,
}

// ─── SessionStore ──────────────────────────────────────────────────────────

pub struct SessionStore {
    base: PathBuf,
}

impl SessionStore {
    /// Production path: `~/Library/Application Support/buddy/sessions/` on macOS.
    pub fn new() -> Self {
        let base = directories::BaseDirs::new()
            .map(|d| d.data_dir().join("buddy").join("sessions"))
            .unwrap_or_else(|| PathBuf::from("buddy/sessions"));
        Self { base }
    }

    /// For tests — use an explicit base directory.
    pub fn at(base: PathBuf) -> Self {
        Self { base }
    }

    // ─── path helpers ─────────────────────────────────────────────────────

    fn session_dir(&self, id: &str) -> PathBuf {
        self.base.join(id)
    }

    fn snapshot_path(&self, id: &str) -> PathBuf {
        self.session_dir(id).join("session.json")
    }

    fn journal_path(&self, id: &str) -> PathBuf {
        self.session_dir(id).join("journal.jsonl")
    }

    // ─── internal helpers ─────────────────────────────────────────────────

    fn read_snapshot(&self, id: &str) -> anyhow::Result<Session> {
        let path = self.snapshot_path(id);
        let data = fs::read_to_string(&path)
            .with_context(|| format!("read snapshot {}", path.display()))?;
        let session: Session = serde_json::from_str(&data)
            .with_context(|| format!("parse snapshot {}", path.display()))?;
        Ok(session)
    }

    fn replay_journal(&self, session: &mut Session, id: &str) -> anyhow::Result<()> {
        let path = self.journal_path(id);
        if !path.exists() {
            return Ok(());
        }
        let file = File::open(&path)?;
        for line in BufReader::new(file).lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Mutation>(&line) {
                Ok(m) => {
                    apply(session, m);
                }
                Err(e) => {
                    log::warn!("journal: skipping malformed line: {e}");
                }
            }
        }
        Ok(())
    }

    fn write_snapshot_for(&self, session: &Session) -> anyhow::Result<()> {
        let id = session.id.to_string();
        let dir = self.session_dir(&id);
        fs::create_dir_all(&dir)
            .with_context(|| format!("create session dir {}", dir.display()))?;
        let path = self.snapshot_path(&id);
        let data = serde_json::to_string(session)?;
        fs::write(&path, data.as_bytes())
            .with_context(|| format!("write snapshot {}", path.display()))?;
        Ok(())
    }

    fn truncate_journal(&self, id: &str) {
        let path = self.journal_path(id);
        if let Ok(f) = OpenOptions::new().write(true).open(&path) {
            let _ = f.set_len(0);
        }
    }

    fn journal_has_entries(&self, id: &str) -> bool {
        match fs::metadata(self.journal_path(id)) {
            Ok(m) => m.len() > 0,
            Err(_) => false,
        }
    }

    fn session_ids(&self) -> anyhow::Result<Vec<String>> {
        if !self.base.exists() {
            return Ok(vec![]);
        }
        let mut ids = vec![];
        for entry in fs::read_dir(&self.base)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    ids.push(name.to_string());
                }
            }
        }
        Ok(ids)
    }

    // ─── public API ───────────────────────────────────────────────────────

    /// Load a session by replaying snapshot + journal.
    pub fn load(&self, id: &str) -> anyhow::Result<Session> {
        let mut session = self.read_snapshot(id)?;
        self.replay_journal(&mut session, id)?;
        Ok(session)
    }

    /// Find sessions with non-empty journals (crash survivors), replay them,
    /// mark as Ended, compact. Returns the number of sessions recovered.
    pub fn compact_crashed(&self) -> usize {
        let ids = match self.session_ids() {
            Ok(ids) => ids,
            Err(e) => {
                log::warn!("compact_crashed: could not scan sessions dir: {e}");
                return 0;
            }
        };

        let mut count = 0;
        for id in &ids {
            if !self.journal_has_entries(id) {
                continue;
            }
            match self.load(id) {
                Ok(mut session) => {
                    if session.status != SessionStatus::Ended {
                        apply(&mut session, Mutation::SetStatus(SessionStatus::Ended));
                    }
                    match self.write_snapshot_for(&session) {
                        Ok(_) => {
                            self.truncate_journal(id);
                            count += 1;
                            log::info!("compact_crashed: recovered session {id}");
                        }
                        Err(e) => {
                            log::warn!("compact_crashed: write snapshot for {id} failed: {e}");
                        }
                    }
                }
                Err(e) => {
                    log::warn!("compact_crashed: load session {id} failed: {e}");
                }
            }
        }
        count
    }

    /// List all sessions, newest-first. Skips empty idle sessions (0 entries).
    pub fn list(&self) -> Vec<SessionMeta> {
        let ids = match self.session_ids() {
            Ok(ids) => ids,
            Err(e) => {
                log::warn!("list: could not scan sessions dir: {e}");
                return vec![];
            }
        };

        let mut metas: Vec<SessionMeta> = ids
            .iter()
            .filter_map(|id| {
                // Tolerate unparseable session dirs (e.g. pre-item-model
                // files) so a stray old directory can't wedge startup.
                let session = match self.read_snapshot(id) {
                    Ok(s) => s,
                    Err(e) => {
                        log::warn!("list: skipping unparseable session {id}: {e}");
                        return None;
                    }
                };
                // Filter out sessions that were never really used.
                if session.items.is_empty() && session.status == SessionStatus::Idle {
                    return None;
                }
                let started_at_ms = session
                    .started_at
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                Some(SessionMeta {
                    id: session.id.to_string(),
                    title: session.title.clone(),
                    status: session.status.wire().to_string(),
                    started_at_ms,
                    entry_count: session.transcript_entries().count(),
                })
            })
            .collect();

        metas.sort_by(|a, b| b.started_at_ms.cmp(&a.started_at_ms));
        metas
    }

    /// Delete a session directory entirely.
    pub fn delete(&self, id: &str) -> anyhow::Result<()> {
        let dir = self.session_dir(id);
        if dir.exists() {
            fs::remove_dir_all(&dir)
                .with_context(|| format!("delete {}", dir.display()))?;
        }
        Ok(())
    }

    /// Rename a session: load, update title, compact.
    pub fn rename(&self, id: &str, title: &str) -> anyhow::Result<()> {
        let mut session = self.load(id)?;
        session.title = title.to_string();
        self.write_snapshot_for(&session)?;
        self.truncate_journal(id);
        Ok(())
    }

    /// Create a [`SessionHandle`] for the given session, writing the initial snapshot.
    pub fn create_handle(&self, session: &Session) -> anyhow::Result<SessionHandle> {
        let id = session.id.to_string();
        let dir = self.session_dir(&id);
        fs::create_dir_all(&dir)
            .with_context(|| format!("create session dir {}", dir.display()))?;

        // Write the initial snapshot so the session appears in listings immediately.
        self.write_snapshot_for(session)?;

        let journal_path = self.journal_path(&id);
        let journal = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal_path)
            .with_context(|| format!("open journal {}", journal_path.display()))?;

        Ok(SessionHandle { dir, journal: Mutex::new(journal) })
    }
}

// ─── SessionHandle ─────────────────────────────────────────────────────────

/// A live handle to an open session's journal file.
pub struct SessionHandle {
    dir: PathBuf,
    journal: Mutex<File>,
}

impl SessionHandle {
    fn snapshot_path(&self) -> PathBuf {
        self.dir.join("session.json")
    }

    /// Append a mutation to the journal.
    /// Fsyncs only for `UpsertTranscript` mutations with a `Confirmed` entry state.
    pub fn append(&self, mutation: &Mutation) {
        let json = match serde_json::to_string(mutation) {
            Ok(j) => j,
            Err(e) => {
                log::error!("journal append: serialize failed: {e}");
                return;
            }
        };

        let should_fsync = matches!(
            mutation,
            Mutation::UpsertTranscript(e) if e.state == EntryState::Confirmed
        );

        let mut guard = self.journal.lock().unwrap();
        if let Err(e) = writeln!(guard, "{json}") {
            log::error!("journal append: write failed: {e}");
            return;
        }
        if should_fsync {
            let _ = guard.sync_data();
        }
    }

    /// Write the full session snapshot and truncate the journal to zero bytes.
    pub fn compact(&self, session: &Session) {
        let data = match serde_json::to_string(session) {
            Ok(d) => d,
            Err(e) => {
                log::error!("compact: serialize failed: {e}");
                return;
            }
        };

        let path = self.snapshot_path();
        if let Err(e) = fs::write(&path, data.as_bytes()) {
            log::error!("compact: write snapshot {} failed: {e}", path.display());
            return;
        }

        let guard = self.journal.lock().unwrap();
        let _ = guard.set_len(0);
    }
}

// ─── tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Mutation;
    use crate::transcript::{EntryState, Speaker, TranscriptEntry};
    use std::time::SystemTime;
    use tempfile::TempDir;
    use uuid::Uuid;

    fn make_store(dir: &TempDir) -> SessionStore {
        SessionStore::at(dir.path().to_path_buf())
    }

    fn confirmed_entry(text: &str) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::You,
            text: text.to_string(),
            state: EntryState::Confirmed,
            timestamp: SystemTime::now(),
            source_offset_ms: None,
        }
    }

    fn provisional_entry(text: &str) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::You,
            text: text.to_string(),
            state: EntryState::Provisional,
            timestamp: SystemTime::now(),
            source_offset_ms: None,
        }
    }

    #[test]
    fn snapshot_and_journal_replay_equality() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        // Build the session through mutations.
        let mut session = Session::new();
        let e1 = confirmed_entry("hello");
        let e2 = confirmed_entry("world");
        apply(&mut session, Mutation::UpsertTranscript(e1.clone()));
        apply(&mut session, Mutation::UpsertTranscript(e2.clone()));

        // Write snapshot + journal manually.
        store.write_snapshot_for(&session).unwrap();
        let id = session.id.to_string();
        // Journal has one extra mutation after snapshot.
        let e3 = confirmed_entry("extra");
        let journal_path = store.journal_path(&id);
        let mut f = fs::File::create(&journal_path).unwrap();
        writeln!(f, "{}", serde_json::to_string(&Mutation::UpsertTranscript(e3.clone())).unwrap())
            .unwrap();

        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.items.len(), 3);
        assert_eq!(loaded.items[2].text(), "extra");
    }

    #[test]
    fn compact_then_load() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        let mut session = Session::new();
        let e = confirmed_entry("first");
        apply(&mut session, Mutation::UpsertTranscript(e));

        let handle = store.create_handle(&session).unwrap();
        let e2 = confirmed_entry("second");
        apply(&mut session, Mutation::UpsertTranscript(e2.clone()));

        // Compact writes snapshot and truncates journal.
        handle.compact(&session);

        let id = session.id.to_string();
        // Journal should now be empty.
        let journal_len = fs::metadata(store.journal_path(&id)).unwrap().len();
        assert_eq!(journal_len, 0, "journal must be truncated after compact");

        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.items.len(), 2);
        assert_eq!(loaded.items[1].text(), "second");
    }

    #[test]
    fn crash_recovery() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        // Create a session with a non-empty journal (simulating a crash).
        let mut session = Session::new();
        apply(&mut session, Mutation::SetStatus(SessionStatus::Recording));
        apply(&mut session, Mutation::UpsertTranscript(confirmed_entry("crash")));

        // Write snapshot at idle state.
        let base_session = Session::new();
        store.write_snapshot_for(&base_session).unwrap();
        let id = base_session.id.to_string();

        // Write a journal with some entries.
        let journal_path = store.journal_path(&id);
        let mut jf = fs::File::create(&journal_path).unwrap();
        let m1 = Mutation::SetStatus(SessionStatus::Recording);
        let m2 = Mutation::UpsertTranscript(confirmed_entry("crash entry"));
        writeln!(jf, "{}", serde_json::to_string(&m1).unwrap()).unwrap();
        writeln!(jf, "{}", serde_json::to_string(&m2).unwrap()).unwrap();
        drop(jf);

        let recovered = store.compact_crashed();
        assert_eq!(recovered, 1);

        // Journal should now be empty.
        assert_eq!(fs::metadata(&journal_path).unwrap().len(), 0);

        // Loaded session should be Ended with the entry.
        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.status, SessionStatus::Ended);
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(loaded.items[0].text(), "crash entry");
    }

    #[test]
    fn list_sorted_newest_first() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        // Create three sessions with different timestamps.
        for i in 0u64..3 {
            let mut s = Session::new();
            s.started_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i * 1000);
            apply(&mut s, Mutation::UpsertTranscript(confirmed_entry(&format!("entry {i}"))));
            store.write_snapshot_for(&s).unwrap();
        }

        let list = store.list();
        assert_eq!(list.len(), 3);
        // Newest first.
        assert!(list[0].started_at_ms > list[1].started_at_ms);
        assert!(list[1].started_at_ms > list[2].started_at_ms);
    }

    #[test]
    fn list_filters_empty_idle_sessions() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        // Empty idle session — should be filtered out.
        let s1 = Session::new();
        store.write_snapshot_for(&s1).unwrap();

        // Session with entries — should appear.
        let mut s2 = Session::new();
        apply(&mut s2, Mutation::UpsertTranscript(confirmed_entry("hello")));
        store.write_snapshot_for(&s2).unwrap();

        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].entry_count, 1);
    }

    #[test]
    fn delete_removes_session() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        let mut s = Session::new();
        apply(&mut s, Mutation::UpsertTranscript(confirmed_entry("hi")));
        store.write_snapshot_for(&s).unwrap();
        let id = s.id.to_string();

        assert_eq!(store.list().len(), 1);
        store.delete(&id).unwrap();
        assert_eq!(store.list().len(), 0);
    }

    #[test]
    fn rename_persists() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        let mut s = Session::new();
        apply(&mut s, Mutation::UpsertTranscript(confirmed_entry("hi")));
        store.write_snapshot_for(&s).unwrap();
        let id = s.id.to_string();

        store.rename(&id, "My Renamed Session").unwrap();
        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.title, "My Renamed Session");
    }

    #[test]
    fn handle_append_and_compact() {
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);

        let session = Session::new();
        let handle = store.create_handle(&session).unwrap();
        let id = session.id.to_string();

        let e = confirmed_entry("logged");
        handle.append(&Mutation::UpsertTranscript(e.clone()));

        // Journal should have one line.
        let content = fs::read_to_string(store.journal_path(&id)).unwrap();
        assert_eq!(content.lines().count(), 1);

        // After compact, journal is empty.
        let mut session2 = session.clone();
        apply(&mut session2, Mutation::UpsertTranscript(e));
        handle.compact(&session2);

        let content2 = fs::read_to_string(store.journal_path(&id)).unwrap();
        assert!(content2.trim().is_empty());

        // Snapshot should have the entry.
        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.items.len(), 1);
    }

    #[test]
    fn provisional_entries_not_fsynced() {
        // Just verify no panic on provisional append.
        let dir = TempDir::new().unwrap();
        let store = make_store(&dir);
        let session = Session::new();
        let handle = store.create_handle(&session).unwrap();
        handle.append(&Mutation::UpsertTranscript(provisional_entry("draft")));
        // No assertion needed; just verify it doesn't panic.
    }
}
