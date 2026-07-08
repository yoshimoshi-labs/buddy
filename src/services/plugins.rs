//! Owns the plugin configs and invocation resolution.
//!
//! Plugins are loaded from `plugins.json`; the cache is refreshed whenever the
//! frontend asks for the list. The builtin "custom" plugin (template `{{prompt}}`)
//! is always injected if absent from the file, enabling the freeform ask bar
//! without a special-case branch in `resolve_invocation`.

use std::sync::{Arc, Mutex};

use std::str::FromStr;

use crate::plugins::{self, PluginConfig, ProviderKind};
use crate::session::LLMThread;

use super::SettingsService;

const CUSTOM_PLUGIN_ID: &str = "custom";

fn custom_builtin() -> PluginConfig {
    PluginConfig {
        id: CUSTOM_PLUGIN_ID.to_string(),
        name: "Custom".to_string(),
        provider: ProviderKind::Anthropic,
        model: "claude-sonnet-4-6".to_string(),
        template: "{{prompt}}".to_string(),
    }
}

/// A resolved invocation ready to send to a provider.
pub struct Resolved {
    pub prompt: String,
    pub model: String,
    pub provider: ProviderKind,
    pub plugin_name: String,
}

pub struct PluginService {
    settings: Arc<SettingsService>,
    cache: Mutex<Vec<PluginConfig>>,
}

impl PluginService {
    pub fn new(settings: Arc<SettingsService>) -> Self {
        let initial = Self::with_builtin(plugins::load_plugins());
        Self { settings, cache: Mutex::new(initial) }
    }

    /// Inject the builtin "custom" plugin if not already present.
    fn with_builtin(mut plugins: Vec<PluginConfig>) -> Vec<PluginConfig> {
        if !plugins.iter().any(|p| p.id == CUSTOM_PLUGIN_ID) {
            plugins.insert(0, custom_builtin());
        }
        plugins
    }

    /// Reload from disk, inject the builtin, and return all plugins not
    /// disabled in settings.
    pub fn list_enabled(&self) -> Vec<PluginConfig> {
        let fresh = self.reload();
        let disabled = self.settings.get().disabled_plugins;
        fresh.into_iter().filter(|p| !disabled.contains(&p.id)).collect()
    }

    /// Reload from disk, inject the builtin, and return every plugin.
    pub fn list_all(&self) -> Vec<PluginConfig> {
        self.reload()
    }

    fn reload(&self) -> Vec<PluginConfig> {
        let fresh = Self::with_builtin(plugins::load_plugins());
        *self.cache.lock().unwrap() = fresh.clone();
        fresh
    }

    /// Upsert a plugin and persist to disk. The builtin "custom" plugin can be
    /// saved (allowing provider/model edits) but its id is reserved.
    pub fn save_plugin(&self, plugin: PluginConfig) -> Result<(), String> {
        let mut cache = self.cache.lock().unwrap();
        let idx = cache.iter().position(|p| p.id == plugin.id);
        match idx {
            Some(i) => cache[i] = plugin,
            None => cache.push(plugin),
        }
        // Persist all non-builtin plugins; the custom builtin persists when
        // explicitly saved, overwriting the injected default.
        plugins::save_plugins(&cache).map_err(|e| e.to_string())
    }

    /// Delete a plugin by id and persist. Returns an error if the id is not
    /// found or if removing it would leave the builtin with no representation
    /// (we can't delete the custom builtin from the file if it's not there).
    pub fn delete_plugin(&self, plugin_id: &str) -> Result<(), String> {
        if plugin_id == CUSTOM_PLUGIN_ID {
            return Err("The built-in 'custom' plugin cannot be deleted.".to_string());
        }
        let mut cache = self.cache.lock().unwrap();
        let before = cache.len();
        cache.retain(|p| p.id != plugin_id);
        if cache.len() == before {
            return Err(format!("Plugin not found: {plugin_id}"));
        }
        plugins::save_plugins(&cache).map_err(|e| e.to_string())
    }

    /// Turn an invocation request into a concrete prompt/model/provider.
    /// Uses `{{selection}}` and `{{prompt}}` template substitution uniformly,
    /// including the builtin "custom" plugin.
    pub fn resolve_invocation(
        &self,
        plugin_id: &str,
        selection_text: &str,
        custom_prompt: Option<String>,
    ) -> Result<Resolved, String> {
        let cache = self.cache.lock().unwrap();
        let plugin = cache
            .iter()
            .find(|p| p.id == plugin_id)
            .ok_or_else(|| format!("Plugin not found: {plugin_id}"))?;

        // Guard: if the template uses {{prompt}} but no custom_prompt was given.
        if plugin.template.contains("{{prompt}}") && custom_prompt.is_none() {
            return Err("custom_prompt is required for this plugin's template".to_string());
        }

        let prompt = plugins::expand_template(
            &plugin.template,
            selection_text,
            custom_prompt.as_deref(),
        );

        Ok(Resolved {
            prompt,
            model: plugin.model.clone(),
            provider: plugin.provider,
            plugin_name: plugin.name.clone(),
        })
    }

    /// Resolve a rerun of an existing thread: the provider follows the current
    /// plugin config if it still exists, else the thread's recorded provider
    /// snapshot (parsed back from its `String`). Falls back to Anthropic if the
    /// recorded string is not a recognized provider.
    pub fn resolve_rerun(&self, thread: &LLMThread) -> (String, String, ProviderKind) {
        let cache = self.cache.lock().unwrap();
        let provider = cache
            .iter()
            .find(|p| p.id == thread.plugin_id)
            .map(|p| p.provider)
            .unwrap_or_else(|| {
                ProviderKind::from_str(&thread.provider).unwrap_or(ProviderKind::Anthropic)
            });
        (thread.prompt().to_string(), thread.model.clone(), provider)
    }
}
