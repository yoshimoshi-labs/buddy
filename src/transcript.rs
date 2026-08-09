use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Speaker {
    You,
    Them,
    /// A single-source file transcription — rendered with no speaker prefix.
    File,
}

impl std::fmt::Display for Speaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Speaker::You => write!(f, "You"),
            Speaker::Them => write!(f, "Them"),
            Speaker::File => write!(f, "File"),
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
    /// Position of this utterance's speech start relative to the beginning of
    /// the source audio file, in milliseconds. `Some` for file transcriptions,
    /// `None` for live sources (which render the wall-clock `timestamp`).
    /// Serde `default` + `skip_serializing_if` keep pre-change journals /
    /// `session.json` deserializing unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_offset_ms: Option<u64>,
}

/// Render a source-audio offset in milliseconds as `m:ss` (or `h:mm:ss` once the
/// offset reaches one hour).
pub fn format_offset(ms: u64) -> String {
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

/// Format a `TranscriptEntry` into the on-disk line. Live entries render as
/// `[HH:MM:SS] Speaker: text\n`; file entries (`source_offset_ms` set,
/// `Speaker::File`) render as `[m:ss] text\n` with no speaker prefix.
pub fn format_line(entry: &TranscriptEntry) -> String {
    let stamp = match entry.source_offset_ms {
        Some(ms) => format_offset(ms),
        None => {
            let dt: DateTime<Local> = entry.timestamp.into();
            dt.format("%H:%M:%S").to_string()
        }
    };
    match entry.speaker {
        Speaker::File => format!("[{}] {}\n", stamp, entry.text),
        speaker => format!("[{}] {}: {}\n", stamp, speaker, entry.text),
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
            source_offset_ms: None,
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
    fn format_offset_renders_m_ss_then_h_mm_ss() {
        assert_eq!(format_offset(0), "0:00");
        assert_eq!(format_offset(3_000), "0:03");
        assert_eq!(format_offset(63_000), "1:03");
        assert_eq!(format_offset(599_000), "9:59");
        // 1h 2m 5s
        assert_eq!(format_offset(3_725_000), "1:02:05");
    }

    #[test]
    fn format_line_file_entry_has_offset_and_no_prefix() {
        let entry = TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::File,
            text: "hello world".to_string(),
            state: EntryState::Confirmed,
            timestamp: std::time::SystemTime::now(),
            source_offset_ms: Some(63_000),
        };
        assert_eq!(format_line(&entry), "[1:03] hello world\n");
    }

    #[test]
    fn deserialize_pre_change_journal_line_defaults_offset_to_none() {
        // A journal line written before `source_offset_ms` existed.
        let json = r#"{
            "utterance_id": "550e8400-e29b-41d4-a716-446655440000",
            "speaker": "You",
            "text": "legacy line",
            "state": "Confirmed",
            "timestamp": { "secs_since_epoch": 1705328121, "nanos_since_epoch": 0 }
        }"#;
        let entry: TranscriptEntry = serde_json::from_str(json).expect("legacy line must parse");
        assert_eq!(entry.source_offset_ms, None);
        assert_eq!(entry.text, "legacy line");
        // And a `None` offset is omitted on re-serialization (skip_serializing_if).
        let round = serde_json::to_string(&entry).unwrap();
        assert!(!round.contains("source_offset_ms"), "None offset must not serialize");
    }
}
