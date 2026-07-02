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

/// Upsert a `TranscriptEntry` into a list keyed by `utterance_id`.
/// Returns `true` if a new entry was appended.
pub fn upsert_entry(entries: &mut Vec<TranscriptEntry>, incoming: TranscriptEntry) -> bool {
    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.utterance_id == incoming.utterance_id)
    {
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
