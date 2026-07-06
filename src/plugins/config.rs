use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginConfig {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub model: String,
    /// Prompt template — must contain `{{selection}}`.
    pub template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginsFile {
    pub plugins: Vec<PluginConfig>,
}

pub fn plugins_file_path() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .map(|home| PathBuf::from(home).join(".config").join("buddy").join("plugins.json"))
        .unwrap_or_else(|| PathBuf::from("plugins.json"))
}

/// Loads plugins from `~/.config/buddy/plugins.json`.
/// Returns an empty vec when the file is absent; logs a warning on parse failure.
pub fn load_plugins() -> Vec<PluginConfig> {
    let path = plugins_file_path();
    let data = match std::fs::read_to_string(&path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            log::warn!("Could not read plugins.json at {}: {e}", path.display());
            return Vec::new();
        }
    };
    match serde_json::from_str::<PluginsFile>(&data) {
        Ok(f) => f.plugins,
        Err(e) => {
            log::warn!("Failed to parse plugins.json: {e}");
            Vec::new()
        }
    }
}
