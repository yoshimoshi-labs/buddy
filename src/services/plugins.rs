//! Owns the plugin configs and invocation resolution.
//!
//! Plugins are loaded from `plugins.json`; the cache is refreshed whenever the
//! frontend asks for the list. Resolution (turning a `plugin_id` + selection
//! into a concrete prompt/model/provider) lives here; the actual LLM call
//! stays in the command layer where the async runtime is.

use std::sync::{Arc, Mutex};

use crate::plugins::{self, PluginConfig};
use crate::session::LLMThread;

use super::SettingsService;

/// A resolved invocation ready to send to a provider.
pub struct Resolved {
    pub prompt: String,
    pub model: String,
    pub provider: String,
    pub plugin_name: String,
}

pub struct PluginService {
    settings: Arc<SettingsService>,
    cache: Mutex<Vec<PluginConfig>>,
}

impl PluginService {
    pub fn new(settings: Arc<SettingsService>) -> Self {
        Self { settings, cache: Mutex::new(plugins::load_plugins()) }
    }

    /// Reload from disk and return the plugins not disabled in settings.
    pub fn list_enabled(&self) -> Vec<PluginConfig> {
        let fresh = self.reload();
        let disabled = self.settings.get().disabled_plugins;
        fresh.into_iter().filter(|p| !disabled.contains(&p.id)).collect()
    }

    /// Reload from disk and return every plugin (enabled or not).
    pub fn list_all(&self) -> Vec<PluginConfig> {
        self.reload()
    }

    fn reload(&self) -> Vec<PluginConfig> {
        let fresh = plugins::load_plugins();
        *self.cache.lock().unwrap() = fresh.clone();
        fresh
    }

    /// Turn an invocation request into a concrete prompt/model/provider. Reads
    /// from the cached plugin list.
    pub fn resolve_invocation(
        &self,
        plugin_id: &str,
        selection_text: &str,
        custom_prompt: Option<String>,
    ) -> Result<Resolved, String> {
        let cache = self.cache.lock().unwrap();

        if plugin_id == "custom" {
            let prompt =
                custom_prompt.ok_or("custom_prompt is required for plugin_id=\"custom\"")?;
            let default_id = self.settings.get().default_plugin_id;
            let plugin = default_id
                .as_deref()
                .and_then(|id| cache.iter().find(|p| p.id == id))
                .or_else(|| cache.first());
            let (provider, model) = plugin
                .map(|p| (p.provider.clone(), p.model.clone()))
                .unwrap_or_else(|| ("anthropic".to_string(), "claude-sonnet-4-6".to_string()));
            Ok(Resolved { prompt, model, provider, plugin_name: "Custom".to_string() })
        } else {
            let plugin = cache
                .iter()
                .find(|p| p.id == plugin_id)
                .ok_or_else(|| format!("Plugin not found: {plugin_id}"))?;
            let prompt = plugins::expand_template(&plugin.template, selection_text);
            Ok(Resolved {
                prompt,
                model: plugin.model.clone(),
                provider: plugin.provider.clone(),
                plugin_name: plugin.name.clone(),
            })
        }
    }

    /// Resolve a rerun of an existing thread: the provider follows the plugin
    /// config if it still exists, else the thread's recorded provider.
    pub fn resolve_rerun(&self, thread: &LLMThread) -> (String, String, String) {
        let cache = self.cache.lock().unwrap();
        let provider = cache
            .iter()
            .find(|p| p.id == thread.plugin_id)
            .map(|p| p.provider.clone())
            .unwrap_or_else(|| thread.provider.clone());
        (thread.prompt().to_string(), thread.model.clone(), provider)
    }
}
