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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
