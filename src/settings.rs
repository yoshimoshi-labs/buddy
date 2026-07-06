use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct CustomWhisperConfig {
    pub repo: String,
    pub file: String,
    pub label: String,
    #[serde(default)]
    pub params: Option<String>,
    #[serde(default)]
    pub size_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EngineChoice {
    WhisperTiny,
    WhisperBase,
    WhisperLargeV3Turbo,
    MoonshineTiny,
    CustomWhisper,
}

impl Default for EngineChoice {
    fn default() -> Self {
        EngineChoice::WhisperLargeV3Turbo
    }
}

impl std::fmt::Display for EngineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineChoice::WhisperTiny => write!(f, "Whisper Tiny"),
            EngineChoice::WhisperBase => write!(f, "Whisper Base"),
            EngineChoice::WhisperLargeV3Turbo => write!(f, "Whisper large-v3-turbo"),
            EngineChoice::MoonshineTiny => write!(f, "Moonshine Tiny"),
            EngineChoice::CustomWhisper => write!(f, "Custom Whisper"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub selected_apps: Vec<String>,
    pub confirmed_engine: EngineChoice,
    #[serde(default)]
    pub onboarding_complete: bool,
    #[serde(default)]
    pub custom_whisper: Option<CustomWhisperConfig>,
    #[serde(default)]
    pub anthropic_api_key: Option<String>,
    #[serde(default)]
    pub google_gemini_api_key: Option<String>,
    #[serde(default)]
    pub openai_api_key: Option<String>,
    #[serde(default = "default_plugin_render")]
    pub plugin_render: String,
    #[serde(default)]
    pub auto_export: bool,
    #[serde(default)]
    pub default_plugin_id: Option<String>,
    #[serde(default)]
    pub allow_editing: bool,
    #[serde(default = "default_transcript_variant")]
    pub transcript_variant: String,
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
}

fn default_plugin_render() -> String {
    "inline".to_string()
}

fn default_transcript_variant() -> String {
    "toolbar".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            selected_apps: vec![
                "com.google.Chrome".to_string(),
                "us.zoom.xos".to_string(),
            ],
            confirmed_engine: EngineChoice::default(),
            onboarding_complete: false,
            custom_whisper: None,
            anthropic_api_key: None,
            google_gemini_api_key: None,
            openai_api_key: None,
            plugin_render: default_plugin_render(),
            auto_export: false,
            default_plugin_id: None,
            allow_editing: false,
            transcript_variant: default_transcript_variant(),
            disabled_plugins: Vec::new(),
        }
    }
}

const APP_NAME: &str = "buddy";
const CONFIG_NAME: &str = "settings";

pub fn load() -> Settings {
    confy::load(APP_NAME, CONFIG_NAME).unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<()> {
    confy::store(APP_NAME, CONFIG_NAME, settings)?;
    Ok(())
}

/// A running application as reported by buddy-sck-helper --list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningApp {
    pub bundle_id: String,
    pub name: String,
}

/// Queries the helper binary for the list of running GUI applications.
/// Returns an empty vec (not an error) if the helper is unavailable.
pub fn list_running_apps() -> Vec<RunningApp> {
    let helper_path = match find_helper_binary() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("Cannot list apps — helper not found: {e}");
            return Vec::new();
        }
    };

    let output = match std::process::Command::new(&helper_path)
        .arg("--list")
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            log::warn!("buddy-sck-helper --list failed: {e}");
            return Vec::new();
        }
    };

    match serde_json::from_slice::<Vec<RunningApp>>(&output.stdout) {
        Ok(apps) => apps,
        Err(e) => {
            log::warn!("Failed to parse --list output: {e}");
            Vec::new()
        }
    }
}

fn find_helper_binary() -> anyhow::Result<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let candidate = exe
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .join("buddy-sck-helper");
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for profile in ["debug", "release"] {
        let candidate = manifest_dir
            .join("buddy-sck-helper")
            .join(".build")
            .join(profile)
            .join("buddy-sck-helper");
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(anyhow::anyhow!(
        "buddy-sck-helper not found. Build it with `swift build` inside buddy-sck-helper/."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_serde() {
        let original = Settings {
            selected_apps: vec!["com.example.App".to_string()],
            confirmed_engine: EngineChoice::WhisperBase,
            ..Default::default()
        };
        let json = serde_json::to_string(&original).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.selected_apps, original.selected_apps);
        assert_eq!(restored.confirmed_engine, original.confirmed_engine);
    }

    #[test]
    fn default_settings_are_sane() {
        let s = Settings::default();
        assert!(!s.selected_apps.is_empty(), "default must include at least one app");
        assert_eq!(s.confirmed_engine, EngineChoice::WhisperLargeV3Turbo);
        assert!(!s.onboarding_complete, "onboarding must not be complete by default");
        assert_eq!(s.plugin_render, "inline");
    }

    #[test]
    fn onboarding_complete_round_trips() {
        let original = Settings {
            onboarding_complete: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&original).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert!(restored.onboarding_complete);
    }

    #[test]
    fn plugin_render_defaults_to_inline_when_missing() {
        let json = r#"{"selected_apps":[],"confirmed_engine":"WhisperTiny","onboarding_complete":false}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.plugin_render, "inline");
    }

    #[test]
    fn onboarding_complete_defaults_false_when_missing() {
        // Old config files without the field should default to false.
        let json = r#"{"selected_apps":[],"confirmed_engine":"WhisperTiny"}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(!s.onboarding_complete);
    }
}
