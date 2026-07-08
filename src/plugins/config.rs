use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ProviderKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginConfig {
    pub id: String,
    pub name: String,
    pub provider: ProviderKind,
    pub model: String,
    /// Prompt template. May contain `{{selection}}` and/or `{{prompt}}`.
    pub template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginsFile {
    pub plugins: Vec<PluginConfig>,
}

/// Returns the canonical path for `plugins.json`:
/// `~/Library/Application Support/buddy/plugins.json` (data_dir on macOS).
///
/// On first call, if the file does not yet exist at the new location but does
/// exist at the old location (`~/.config/buddy/plugins.json`), the file is
/// migrated automatically. If migration fails, the old path is returned as a
/// fallback. If neither exists, the new path is returned.
pub fn plugins_file_path() -> PathBuf {
    let new_path = directories::BaseDirs::new()
        .map(|d| d.data_dir().join("buddy").join("plugins.json"))
        .unwrap_or_else(|| PathBuf::from("plugins.json"));

    let old_path = std::env::var("HOME")
        .ok()
        .map(|home| PathBuf::from(home).join(".config").join("buddy").join("plugins.json"))
        .unwrap_or_else(|| PathBuf::from("plugins.json"));

    // Already at new location — done.
    if new_path.exists() {
        return new_path;
    }

    // Nothing at old location either — return new path for future writes.
    if !old_path.exists() {
        return new_path;
    }

    // One-time migration: copy old → new, then remove old.
    if let Some(parent) = new_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            log::warn!("plugins migration: create dir failed: {e}; falling back to old path");
            return old_path;
        }
    }
    if let Err(e) = std::fs::copy(&old_path, &new_path) {
        log::warn!("plugins migration: copy failed: {e}; falling back to old path");
        return old_path;
    }
    // Best-effort removal of the old file.
    if let Err(e) = std::fs::remove_file(&old_path) {
        log::warn!("plugins migration: could not remove old file: {e}");
    }
    log::info!(
        "plugins.json migrated from {} to {}",
        old_path.display(),
        new_path.display()
    );
    new_path
}

/// Write `plugins` to `plugins.json`, creating the file and parent dirs as needed.
pub fn save_plugins(plugins: &[PluginConfig]) -> anyhow::Result<()> {
    let path = plugins_file_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = PluginsFile { plugins: plugins.to_vec() };
    let data = serde_json::to_string_pretty(&file)?;
    std::fs::write(&path, data)?;
    Ok(())
}

/// Loads plugins from the canonical plugins.json location.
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
