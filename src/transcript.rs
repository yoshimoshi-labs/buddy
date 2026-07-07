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

// Upsert semantics (update-in-place, late-provisional guard) live in
// `session::apply` under `Mutation::UpsertTranscript`, where the transcript
// is one kind of session item.

#[cfg(test)]
mod tests {
    use super::*;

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
}
