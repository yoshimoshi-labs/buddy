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
