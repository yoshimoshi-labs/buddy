use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::anthropic::AnthropicProvider;
use super::gemini::GeminiProvider;
use super::ollama::OllamaProvider;
use super::openai::OpenAIProvider;
use crate::session::Turn;

/// The set of LLM backends a plugin can target. Deserialized directly from
/// `plugins.json`, so an unknown provider string fails at config-load time
/// (with the valid variants listed) rather than mid-stream during invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Anthropic,
    Gemini,
    Openai,
    Ollama,
}

impl ProviderKind {
    /// Construct the concrete provider. Infallible: the enum guarantees a valid
    /// variant, so there is no "unknown provider" error arm.
    pub fn build(&self) -> Box<dyn LLMProvider> {
        match self {
            ProviderKind::Anthropic => Box::new(AnthropicProvider),
            ProviderKind::Gemini => Box::new(GeminiProvider),
            ProviderKind::Openai => Box::new(OpenAIProvider),
            ProviderKind::Ollama => Box::new(OllamaProvider::from_config()),
        }
    }

    /// The lowercase wire string, mirroring `#[serde(rename_all = "lowercase")]`.
    /// Used at the `LLMThread`/`ThreadDto` `String` boundary.
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Gemini => "gemini",
            ProviderKind::Openai => "openai",
            ProviderKind::Ollama => "ollama",
        }
    }
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "anthropic" => Ok(ProviderKind::Anthropic),
            "gemini" => Ok(ProviderKind::Gemini),
            "openai" => Ok(ProviderKind::Openai),
            "ollama" => Ok(ProviderKind::Ollama),
            other => Err(format!("Unknown provider: {other}")),
        }
    }
}

pub struct CompletionRequest {
    pub model: String,
    /// Full conversation history; the last element must be a user turn.
    pub turns: Vec<Turn>,
}

pub trait LLMProvider: Send + Sync {
    fn name(&self) -> &str;

    /// Stream a completion, calling `on_delta` for each text chunk.
    /// Returns the fully accumulated response string on success.
    fn stream_complete(
        &self,
        req: &CompletionRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> anyhow::Result<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::PluginConfig;

    #[test]
    fn deserializes_lowercase_provider() {
        let json = r#"{
            "id": "x", "name": "X", "provider": "openai",
            "model": "gpt-x", "template": "{{prompt}}"
        }"#;
        let cfg: PluginConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.provider, ProviderKind::Openai);
    }

    #[test]
    fn unknown_provider_fails_at_parse() {
        let json = r#"{
            "id": "x", "name": "X", "provider": "gpt",
            "model": "gpt-x", "template": "{{prompt}}"
        }"#;
        let err = serde_json::from_str::<PluginConfig>(json).unwrap_err();
        // Fails at deserialization, not at build() during invocation.
        assert!(err.to_string().contains("provider") || err.to_string().contains("variant"));
    }

    #[test]
    fn as_str_from_str_round_trip() {
        for kind in [
            ProviderKind::Anthropic,
            ProviderKind::Gemini,
            ProviderKind::Openai,
            ProviderKind::Ollama,
        ] {
            assert_eq!(kind.as_str().parse::<ProviderKind>().unwrap(), kind);
        }
    }

    #[test]
    fn build_returns_matching_provider() {
        assert_eq!(ProviderKind::Anthropic.build().name(), "anthropic");
        assert_eq!(ProviderKind::Gemini.build().name(), "gemini");
        assert_eq!(ProviderKind::Openai.build().name(), "openai");
    }
}
