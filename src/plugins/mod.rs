mod anthropic;
mod gemini;
mod openai;
pub mod config;
pub mod provider;
pub mod sidecar;

pub use config::{load_plugins, plugins_file_path, PluginConfig, PluginsFile};
pub use sidecar::{LLMThread, Sidecar};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineSelection {
    pub start: usize,
    pub end: usize,
    /// When set, used as the selection text instead of fetching entries by index.
    #[serde(default)]
    pub override_text: Option<String>,
}

impl LineSelection {
    pub fn single(idx: usize) -> Self {
        Self { start: idx, end: idx, override_text: None }
    }

    pub fn all(len: usize) -> Self {
        Self { start: 0, end: len.saturating_sub(1), override_text: None }
    }
}

/// Resolve the text a selection refers to.
///
/// `override_text` wins when set; otherwise the selected entry range is
/// formatted with `format_line` and concatenated. Out-of-range indices are
/// clamped to the last entry; an empty transcript yields an empty string.
pub fn resolve_selection_text(
    entries: &[crate::transcript::TranscriptEntry],
    selection: &LineSelection,
) -> String {
    if let Some(ref override_text) = selection.override_text {
        override_text.clone()
    } else if entries.is_empty() {
        String::new()
    } else {
        let start = selection.start.min(entries.len() - 1);
        let end = selection.end.min(entries.len() - 1);
        entries[start..=end].iter().map(crate::transcript::format_line).collect()
    }
}

/// Expand a plugin prompt template by substituting `{{selection}}`.
pub fn expand_template(template: &str, selection_text: &str) -> String {
    template.replace("{{selection}}", selection_text)
}

use anthropic::AnthropicProvider;
use gemini::GeminiProvider;
use openai::OpenAIProvider;
use provider::LLMProvider;

pub struct ProviderFactory;

impl ProviderFactory {
    pub fn get(provider: &str) -> anyhow::Result<Box<dyn LLMProvider>> {
        match provider {
            "anthropic" => Ok(Box::new(AnthropicProvider)),
            "gemini" => Ok(Box::new(GeminiProvider)),
            "openai" => Ok(Box::new(OpenAIProvider)),
            other => Err(anyhow::anyhow!("Unknown provider: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{EntryState, Speaker, TranscriptEntry};
    use uuid::Uuid;

    fn entry(text: &str) -> TranscriptEntry {
        TranscriptEntry {
            utterance_id: Uuid::new_v4(),
            speaker: Speaker::You,
            text: text.to_string(),
            state: EntryState::Confirmed,
            timestamp: std::time::SystemTime::now(),
        }
    }

    #[test]
    fn override_text_wins_over_indices() {
        let entries = vec![entry("one"), entry("two")];
        let sel = LineSelection {
            start: 0,
            end: 1,
            override_text: Some("overridden".to_string()),
        };
        assert_eq!(resolve_selection_text(&entries, &sel), "overridden");
    }

    #[test]
    fn empty_transcript_resolves_to_empty_string() {
        let sel = LineSelection::single(5);
        assert_eq!(resolve_selection_text(&[], &sel), "");
    }

    #[test]
    fn single_line_selection_formats_that_entry() {
        let entries = vec![entry("first"), entry("second"), entry("third")];
        let text = resolve_selection_text(&entries, &LineSelection::single(1));
        assert!(text.contains("You: second\n"));
        assert!(!text.contains("first"));
        assert!(!text.contains("third"));
    }

    #[test]
    fn range_is_inclusive_and_in_order() {
        let entries = vec![entry("first"), entry("second"), entry("third")];
        let sel = LineSelection { start: 0, end: 2, override_text: None };
        let text = resolve_selection_text(&entries, &sel);
        let first = text.find("first").unwrap();
        let second = text.find("second").unwrap();
        let third = text.find("third").unwrap();
        assert!(first < second && second < third);
        assert_eq!(text.matches('\n').count(), 3, "one line per entry");
    }

    #[test]
    fn out_of_range_indices_clamp_to_last_entry() {
        let entries = vec![entry("first"), entry("second")];
        let sel = LineSelection { start: 5, end: 9, override_text: None };
        let text = resolve_selection_text(&entries, &sel);
        assert!(text.contains("second"));
        assert!(!text.contains("first"));
    }

    #[test]
    fn expand_template_substitutes_selection() {
        let out = expand_template("Summarize this:\n{{selection}}\nBe brief.", "hello world");
        assert_eq!(out, "Summarize this:\nhello world\nBe brief.");
    }

    #[test]
    fn expand_template_replaces_every_occurrence() {
        let out = expand_template("{{selection}} and again {{selection}}", "x");
        assert_eq!(out, "x and again x");
    }

    #[test]
    fn expand_template_without_placeholder_is_unchanged() {
        let out = expand_template("no placeholder here", "ignored");
        assert_eq!(out, "no placeholder here");
    }
}
