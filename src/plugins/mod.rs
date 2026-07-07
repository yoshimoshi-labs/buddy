mod anthropic;
mod gemini;
mod openai;
pub mod config;
pub mod provider;

pub use config::{load_plugins, plugins_file_path, PluginConfig, PluginsFile};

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
