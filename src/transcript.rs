use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::path::PathBuf;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Speaker {
    You,
    Them,
}

impl std::fmt::Display for Speaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Speaker::You => write!(f, "You"),
            Speaker::Them => write!(f, "Them"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryState {
    Provisional,
    Confirmed,
}

#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub utterance_id: Uuid,
    pub speaker: Speaker,
    pub text: String,
    pub state: EntryState,
    pub timestamp: std::time::SystemTime,
}

/// Format a `TranscriptEntry` into the on-disk line: `[HH:MM:SS] Speaker: text\n`.
pub fn format_line(entry: &TranscriptEntry) -> String {
    let dt: DateTime<Local> = entry.timestamp.into();
    format!("[{}] {}: {}\n", dt.format("%H:%M:%S"), entry.speaker, entry.text)
}

/// Manages the per-session transcript file.
///
/// On construction, creates `~/Documents/Buddy/YYYY-MM-DD-HH-MM.txt`.
/// Confirmed entries are appended as they arrive; a correction for an
/// already-written utterance triggers a full rewrite (corrections are rare).
/// `flush_provisionals` is called on Stop to capture any in-flight text.
pub struct SessionFile {
    path: PathBuf,
    /// All written lines in chronological order, keyed by utterance_id.
    lines: Vec<(Uuid, String)>,
    file: File,
}

impl SessionFile {
    pub fn create() -> anyhow::Result<Self> {
        use directories::UserDirs;
        let docs = UserDirs::new()
            .and_then(|u| u.document_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = docs.join("Buddy");
        fs::create_dir_all(&dir)?;

        let filename = Local::now().format("%Y-%m-%d-%H-%M.txt").to_string();
        let path = dir.join(filename);

        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;

        Ok(Self { path, lines: Vec::new(), file })
    }

    /// Append a newly confirmed entry, or rewrite its line if it was already written.
    pub fn write_confirmed(&mut self, entry: &TranscriptEntry) -> io::Result<()> {
        let line = format_line(entry);
        if let Some(slot) = self.lines.iter_mut().find(|(id, _)| *id == entry.utterance_id) {
            slot.1 = line;
            self.rewrite_all()
        } else {
            self.lines.push((entry.utterance_id, line.clone()));
            self.file.seek(io::SeekFrom::End(0))?;
            self.file.write_all(line.as_bytes())
        }
    }

    /// Write any remaining provisional entries to disk and flush. Called on Stop.
    pub fn flush_provisionals(&mut self, entries: &[TranscriptEntry]) -> io::Result<()> {
        let mut wrote = false;
        for entry in entries {
            if entry.state == EntryState::Provisional
                && !self.lines.iter().any(|(id, _)| *id == entry.utterance_id)
            {
                let line = format_line(entry);
                self.lines.push((entry.utterance_id, line.clone()));
                self.file.seek(io::SeekFrom::End(0))?;
                self.file.write_all(line.as_bytes())?;
                wrote = true;
            }
        }
        if wrote {
            self.file.flush()?;
        }
        Ok(())
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    fn rewrite_all(&mut self) -> io::Result<()> {
        self.file.seek(io::SeekFrom::Start(0))?;
        self.file.set_len(0)?;
        for (_, line) in &self.lines {
            self.file.write_all(line.as_bytes())?;
        }
        self.file.flush()
    }
}

/// Write transcript text to a timestamped file in `~/Documents/Buddy/`.
/// Returns the path of the written file.
pub fn write_to_default_location(text: &str) -> anyhow::Result<std::path::PathBuf> {
    use directories::UserDirs;
    let docs = UserDirs::new()
        .and_then(|u| u.document_dir().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let dir = docs.join("Buddy");
    std::fs::create_dir_all(&dir)?;
    let filename = Local::now().format("%Y-%m-%d-%H-%M.txt").to_string();
    let path = dir.join(filename);
    std::fs::write(&path, text.as_bytes())?;
    Ok(path)
}

/// Upsert a `TranscriptEntry` into a list keyed by `utterance_id`.
/// Returns `true` if a new entry was appended.
/// A late provisional arriving after a confirmed entry for the same utterance is silently ignored.
pub fn upsert_entry(entries: &mut Vec<TranscriptEntry>, incoming: TranscriptEntry) -> bool {
    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.utterance_id == incoming.utterance_id)
    {
        if existing.state == EntryState::Confirmed && incoming.state == EntryState::Provisional {
            return false;
        }
        existing.text = incoming.text;
        existing.state = incoming.state;
        false
    } else {
        entries.push(incoming);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn make_entry_at(id: Uuid, text: &str, state: EntryState, ts: SystemTime) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: id,
            speaker: Speaker::You,
            text: text.to_string(),
            state,
            timestamp: ts,
        }
    }

    #[test]
    fn format_line_exact() {
        use std::time::{Duration, UNIX_EPOCH};
        // 2024-01-15 14:32:01 UTC — pick a fixed instant we can compute.
        // chrono formats in local time, so we verify structure, not exact hour.
        let ts = UNIX_EPOCH + Duration::from_secs(1_705_328_121);
        let id = Uuid::new_v4();
        let entry = TranscriptEntry {
            utterance_id: id,
            speaker: Speaker::You,
            text: "hello world".to_string(),
            state: EntryState::Confirmed,
            timestamp: ts,
        };
        let line = format_line(&entry);
        assert!(line.starts_with('['), "must start with '['");
        assert!(line.contains("] You: hello world\n"), "must contain speaker and text");
        // [HH:MM:SS] format: 10 chars for the bracket section
        let bracket_end = line.find(']').expect("closing bracket");
        let time_part = &line[1..bracket_end];
        let parts: Vec<&str> = time_part.split(':').collect();
        assert_eq!(parts.len(), 3, "time must be HH:MM:SS");
        for part in &parts {
            assert_eq!(part.len(), 2, "each time component must be 2 digits");
        }
    }

    #[test]
    fn session_file_append_then_correct() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");

        // Build a SessionFile manually pointing at our temp path.
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let mut sf = SessionFile { path: path.clone(), lines: Vec::new(), file };

        let id = Uuid::new_v4();
        let ts = SystemTime::now();

        let entry1 = make_entry_at(id, "first version", EntryState::Confirmed, ts);
        sf.write_confirmed(&entry1).unwrap();

        // Correction for the same utterance.
        let entry2 = make_entry_at(id, "corrected version", EntryState::Confirmed, ts);
        sf.write_confirmed(&entry2).unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        // Must appear exactly once and contain the corrected text.
        assert_eq!(content.matches("corrected version").count(), 1);
        assert!(!content.contains("first version"), "old text must be gone after correction");
    }

    #[test]
    fn session_file_flush_provisionals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");

        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let mut sf = SessionFile { path: path.clone(), lines: Vec::new(), file };

        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();
        let ts = SystemTime::now();

        // id1 already confirmed.
        let confirmed = make_entry_at(id1, "confirmed text", EntryState::Confirmed, ts);
        sf.write_confirmed(&confirmed).unwrap();

        // id2 is still provisional at stop time.
        let entries = vec![
            make_entry_at(id1, "confirmed text", EntryState::Confirmed, ts),
            make_entry_at(id2, "provisional text", EntryState::Provisional, ts),
        ];
        sf.flush_provisionals(&entries).unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("confirmed text"));
        assert!(content.contains("provisional text"), "provisional at stop must appear in output");
        // id1 must not be duplicated.
        assert_eq!(content.matches("confirmed text").count(), 1);
    }

    fn make_entry(id: Uuid, text: &str, state: EntryState) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: id,
            speaker: Speaker::You,
            text: text.to_string(),
            state,
            timestamp: SystemTime::now(),
        }
    }

    #[test]
    fn new_id_appends() {
        let mut entries = Vec::new();
        let id = Uuid::new_v4();
        upsert_entry(&mut entries, make_entry(id, "hello", EntryState::Provisional));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "hello");
    }

    #[test]
    fn existing_id_updates_in_place() {
        let mut entries = Vec::new();
        let id = Uuid::new_v4();
        upsert_entry(&mut entries, make_entry(id, "hello", EntryState::Provisional));
        upsert_entry(
            &mut entries,
            make_entry(id, "hello world", EntryState::Confirmed),
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "hello world");
        assert_eq!(entries[0].state, EntryState::Confirmed);
    }

    #[test]
    fn late_provisional_after_confirmed_is_ignored() {
        let mut entries = Vec::new();
        let id = Uuid::new_v4();
        upsert_entry(&mut entries, make_entry(id, "hello", EntryState::Provisional));
        upsert_entry(
            &mut entries,
            make_entry(id, "hello world", EntryState::Confirmed),
        );
        // Late provisional must not overwrite the confirmed entry
        upsert_entry(
            &mut entries,
            make_entry(id, "stale preview", EntryState::Provisional),
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "hello world");
        assert_eq!(entries[0].state, EntryState::Confirmed);
    }

    #[test]
    fn order_preserved() {
        let mut entries = Vec::new();
        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();
        let id3 = Uuid::new_v4();
        upsert_entry(&mut entries, make_entry(id1, "first", EntryState::Confirmed));
        upsert_entry(&mut entries, make_entry(id2, "second", EntryState::Confirmed));
        upsert_entry(&mut entries, make_entry(id3, "third", EntryState::Confirmed));
        upsert_entry(
            &mut entries,
            make_entry(id2, "second updated", EntryState::Confirmed),
        );
        assert_eq!(entries[0].utterance_id, id1);
        assert_eq!(entries[1].utterance_id, id2);
        assert_eq!(entries[1].text, "second updated");
        assert_eq!(entries[2].utterance_id, id3);
    }
}
