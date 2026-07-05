mod anthropic;
mod openai;
pub mod config;
pub mod provider;

pub use config::{load_plugins, plugins_file_path, PluginConfig, PluginsFile};

use anthropic::AnthropicProvider;
use openai::OpenAIProvider;
use provider::LLMProvider;

pub struct ProviderFactory;

impl ProviderFactory {
    pub fn get(provider: &str) -> anyhow::Result<Box<dyn LLMProvider>> {
        match provider {
            "anthropic" => Ok(Box::new(AnthropicProvider)),
            "openai" => Ok(Box::new(OpenAIProvider)),
            other => Err(anyhow::anyhow!("Unknown provider: {other}")),
        }
    }
}
