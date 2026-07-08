mod anthropic;
mod gemini;
pub mod ollama;
mod openai;
pub mod config;
pub mod provider;

pub use config::{load_plugins, plugins_file_path, save_plugins, PluginConfig, PluginsFile};
pub use provider::{CompletionRequest, LLMProvider};

/// Expand a plugin prompt template, substituting `{{selection}}` and/or
/// `{{prompt}}`. Either placeholder is left verbatim if no value is supplied.
pub fn expand_template(template: &str, selection_text: &str, prompt: Option<&str>) -> String {
    let out = template.replace("{{selection}}", selection_text);
    match prompt {
        Some(p) => out.replace("{{prompt}}", p),
        None => out,
    }
}

use anthropic::AnthropicProvider;
use gemini::GeminiProvider;
use ollama::OllamaProvider;
use openai::OpenAIProvider;

pub struct ProviderFactory;

impl ProviderFactory {
    pub fn get(provider: &str) -> anyhow::Result<Box<dyn LLMProvider>> {
        match provider {
            "anthropic" => Ok(Box::new(AnthropicProvider)),
            "gemini" => Ok(Box::new(GeminiProvider)),
            "openai" => Ok(Box::new(OpenAIProvider)),
            "ollama" => Ok(Box::new(OllamaProvider::from_config())),
            other => Err(anyhow::anyhow!("Unknown provider: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_template_substitutes_selection() {
        let out = expand_template("Summarize this:\n{{selection}}\nBe brief.", "hello world", None);
        assert_eq!(out, "Summarize this:\nhello world\nBe brief.");
    }

    #[test]
    fn expand_template_replaces_every_occurrence() {
        let out = expand_template("{{selection}} and again {{selection}}", "x", None);
        assert_eq!(out, "x and again x");
    }

    #[test]
    fn expand_template_without_placeholder_is_unchanged() {
        let out = expand_template("no placeholder here", "ignored", None);
        assert_eq!(out, "no placeholder here");
    }

    #[test]
    fn expand_template_substitutes_prompt() {
        let out = expand_template("{{prompt}}", "selection", Some("ask me this"));
        assert_eq!(out, "ask me this");
    }

    #[test]
    fn expand_template_substitutes_both() {
        let out = expand_template("Context: {{selection}}\nTask: {{prompt}}", "text", Some("summarize"));
        assert_eq!(out, "Context: text\nTask: summarize");
    }
}
