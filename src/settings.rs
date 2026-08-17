use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::models::{ModelId, DEFAULT_MODEL_ID, MOONSHINE_TINY_ID};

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

/// Persisted configuration for one watched-folder rule. Each rule recursively
/// scans `input`, transcribes new/stable media files, and writes each transcript
/// to the mirrored path under `output`; `format` is the export format string
/// (`"txt"` / `"md"`), matching the file-batch command's wire format. Users may
/// configure any number of rules (`Settings::folder_watch_rules`).
///
/// `id` is stable for a rule's lifetime (routes activity-log entries and the
/// per-rule processed set); `name` is a human label, auto-derived from the input
/// folder's basename at creation and freely renamable. Both carry `#[serde(default)]`
/// so a legacy single-watcher config (which had neither) migrates cleanly — see
/// [`Settings::normalize`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderWatchConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub input: String,
    pub output: String,
    #[serde(default = "default_watch_format")]
    pub format: String,
    #[serde(default)]
    pub enabled: bool,
}

fn default_watch_format() -> String {
    "txt".to_string()
}

/// A fresh, stable rule id. Uses a v4 uuid so two rules watching the same folder
/// never collide.
pub fn new_watch_rule_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Human label for a watch rule, derived from its input folder's basename
/// (e.g. `/Users/me/Recordings` → `Recordings`). Falls back to the raw path when
/// there's no final component.
pub fn derive_watch_rule_name(input: &str) -> String {
    std::path::Path::new(input)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| input.to_string())
}

/// Legacy marker: pre-registry settings stored `confirmed_engine = "CustomWhisper"`.
/// `normalize()` resolves it to the first custom model's real id.
const LEGACY_CUSTOM_SENTINEL: &str = "CustomWhisper";

/// Which transcription engine to use. `Whisper` is the portable default;
/// `Apple` is the native on-device `SpeechAnalyzer` path (macOS 26+ only).
///
/// This is the *only* choice type the pipeline / services / UI reason about —
/// the single factory (`services::make_file_transcriber`) is the one place that
/// turns a variant into a concrete engine (the strategy pattern).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EngineChoice {
    #[default]
    Whisper,
    Apple,
}

fn default_model_id() -> ModelId {
    ModelId::from(DEFAULT_MODEL_ID)
}

fn default_preview_model_id() -> ModelId {
    ModelId::from(MOONSHINE_TINY_ID)
}

/// Accepts either a new-style model id ("whisper-tiny") or a legacy
/// `EngineChoice` variant name ("WhisperTiny") and maps it to a `ModelId`.
fn de_model_id<'de, D>(deserializer: D) -> Result<ModelId, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    let id = match raw.as_str() {
        "WhisperTiny" => "whisper-tiny".to_string(),
        "WhisperBase" => "whisper-base".to_string(),
        "WhisperLargeV3Turbo" => "whisper-large-v3-turbo".to_string(),
        "MoonshineTiny" => "moonshine-tiny".to_string(),
        _ => raw, // includes the CustomWhisper sentinel, resolved in normalize()
    };
    Ok(ModelId::new(id))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub selected_apps: Vec<String>,
    #[serde(
        default = "default_model_id",
        alias = "confirmed_engine",
        deserialize_with = "de_model_id"
    )]
    pub confirmed_model: ModelId,
    #[serde(default = "default_preview_model_id", deserialize_with = "de_model_id")]
    pub preview_model: ModelId,
    #[serde(default)]
    pub onboarding_complete: bool,
    /// User-defined whisper models, shown in the registry after the builtins.
    #[serde(default)]
    pub custom_models: Vec<CustomWhisperConfig>,
    /// Legacy single-custom-model field; folded into `custom_models` by `normalize()`.
    #[serde(default, skip_serializing)]
    pub custom_whisper: Option<CustomWhisperConfig>,
    /// Legacy: API keys stored in plaintext. Deserialized on first read so they can be migrated
    /// to the OS keychain; never written back to disk.
    #[serde(default, skip_serializing)]
    pub anthropic_api_key: Option<String>,
    #[serde(default, skip_serializing)]
    pub google_gemini_api_key: Option<String>,
    #[serde(default, skip_serializing)]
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
    /// Collapse the speaker pill on consecutive same-speaker lines so a run
    /// reads as one voice. Defaults on.
    #[serde(default = "default_collapse_speaker_runs")]
    pub collapse_speaker_runs: bool,
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
    #[serde(default)]
    pub allow_preview: bool,
    #[serde(default)]
    pub use_keychain: bool,
    #[serde(default = "default_mic_label")]
    pub mic_label: String,
    #[serde(default = "default_system_label")]
    pub system_label: String,
    #[serde(default = "default_speech_threshold")]
    pub speech_threshold: f32,
    #[serde(default = "default_silence_endpoint_ms")]
    pub silence_endpoint_ms: u32,
    #[serde(default = "default_no_speech_thold")]
    pub no_speech_thold: f32,
    #[serde(default = "default_transcription_language")]
    pub transcription_language: String,
    /// Which transcription engine drives both file and (later) live sessions.
    /// Defaults to Whisper so an unsupported host is never handed the Apple path.
    #[serde(default)]
    pub transcription_engine: EngineChoice,
    /// Apple engine only: bias `SpeechTranscriber` toward responsiveness
    /// (`.fastResults`) — faster but less accurate finals. Ignored by Whisper.
    #[serde(default)]
    pub fast_results: bool,
    /// Apple engine only: drop confirmed results whose mean `.transcriptionConfidence`
    /// is below this (0.0 keeps everything). Ignored by Whisper. Range 0.0–1.0.
    #[serde(default)]
    pub apple_min_confidence: f32,
    /// Apple engine only: words/phrases fed to `AnalysisContext.contextualStrings`
    /// so names and jargon are recognized even when out of the model's vocabulary.
    /// Ignored by Whisper.
    #[serde(default)]
    pub transcription_glossary: Vec<String>,
    /// How many queued files the offline (file-upload) transcriber processes at
    /// once. Defaults to 1 (strictly sequential). Config-file-only for now; raise
    /// it to run N files in parallel, at the cost of N resident engines. Clamped
    /// to at least 1 when read.
    #[serde(default = "default_max_concurrent_files")]
    pub max_concurrent_files: usize,
    /// Watched-folder transcription rules. Empty until the user creates one.
    #[serde(default)]
    pub folder_watch_rules: Vec<FolderWatchConfig>,
    /// Legacy single-watcher field; folded into `folder_watch_rules` by
    /// `normalize()` and never written back.
    #[serde(default, skip_serializing)]
    pub folder_watch: Option<FolderWatchConfig>,
}

fn default_plugin_render() -> String {
    "inline".to_string()
}

fn default_mic_label() -> String {
    "MIC".to_string()
}

fn default_system_label() -> String {
    "SYSTEM".to_string()
}

fn default_speech_threshold() -> f32 { 0.5 }
fn default_silence_endpoint_ms() -> u32 { 500 }
fn default_no_speech_thold() -> f32 { 0.6 }
fn default_transcription_language() -> String { "en".to_string() }

fn default_transcript_variant() -> String {
    "toolbar".to_string()
}

fn default_collapse_speaker_runs() -> bool {
    true
}

fn default_max_concurrent_files() -> usize {
    1
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            selected_apps: vec![
                "com.google.Chrome".to_string(),
                "us.zoom.xos".to_string(),
            ],
            confirmed_model: default_model_id(),
            preview_model: default_preview_model_id(),
            onboarding_complete: false,
            custom_models: Vec::new(),
            custom_whisper: None,
            anthropic_api_key: None,
            google_gemini_api_key: None,
            openai_api_key: None,
            plugin_render: default_plugin_render(),
            auto_export: false,
            default_plugin_id: None,
            allow_editing: false,
            transcript_variant: default_transcript_variant(),
            collapse_speaker_runs: default_collapse_speaker_runs(),
            disabled_plugins: Vec::new(),
            allow_preview: false,
            use_keychain: false,
            mic_label: default_mic_label(),
            system_label: default_system_label(),
            speech_threshold: default_speech_threshold(),
            silence_endpoint_ms: default_silence_endpoint_ms(),
            no_speech_thold: default_no_speech_thold(),
            transcription_language: default_transcription_language(),
            transcription_engine: EngineChoice::default(),
            fast_results: false,
            apple_min_confidence: 0.0,
            transcription_glossary: Vec::new(),
            max_concurrent_files: default_max_concurrent_files(),
            folder_watch_rules: Vec::new(),
            folder_watch: None,
        }
    }
}

const APP_NAME: &str = "buddy";
const CONFIG_NAME: &str = "settings";

impl Settings {
    /// Resolves legacy fields after deserialization: folds the old single
    /// `custom_whisper` entry into `custom_models` and maps a legacy
    /// "CustomWhisper" confirmed engine to that entry's real id.
    pub fn normalize(&mut self) {
        if let Some(cfg) = self.custom_whisper.take() {
            let id = crate::models::custom_model_id(&cfg);
            if !self.custom_models.iter().any(|c| crate::models::custom_model_id(c) == id) {
                self.custom_models.push(cfg);
            }
        }

        if self.confirmed_model.as_str() == LEGACY_CUSTOM_SENTINEL {
            self.confirmed_model = self
                .custom_models
                .first()
                .map(crate::models::custom_model_id)
                .unwrap_or_else(default_model_id);
        }

        // Lift a legacy single `folder_watch` object into the rules list, and
        // backfill id/name on any rule that predates those fields so every rule
        // is addressable. Existing watchers must survive the upgrade.
        if let Some(cfg) = self.folder_watch.take() {
            let already = self
                .folder_watch_rules
                .iter()
                .any(|r| r.input == cfg.input && r.output == cfg.output);
            if !already {
                self.folder_watch_rules.push(cfg);
            }
        }
        for rule in &mut self.folder_watch_rules {
            if rule.id.is_empty() {
                rule.id = new_watch_rule_id();
            }
            if rule.name.is_empty() {
                rule.name = derive_watch_rule_name(&rule.input);
            }
        }
    }
}

pub fn load() -> Settings {
    let mut settings: Settings = confy::load(APP_NAME, CONFIG_NAME).unwrap_or_default();
    settings.normalize();
    migrate_api_keys_to_keychain(&mut settings);
    settings
}

/// If any plaintext API keys are present (loaded from an old settings.toml), move them to the
/// active secret store and save settings back so the plaintext version is removed from disk.
fn migrate_api_keys_to_keychain(settings: &mut Settings) {
    let store = crate::secrets::active_store();
    let mut migrated = false;

    let keys = [
        (&mut settings.anthropic_api_key, "anthropic_api_key"),
        (&mut settings.google_gemini_api_key, "google_gemini_api_key"),
        (&mut settings.openai_api_key, "openai_api_key"),
    ];
    for (field, keychain_key) in keys {
        if let Some(key) = field.take() {
            if !key.is_empty() {
                if let Err(e) = store.set(keychain_key, &key) {
                    log::warn!("Failed to migrate {keychain_key} to keychain: {e}");
                }
            }
            migrated = true;
        }
    }

    if migrated {
        // Persist without the API keys so they're removed from the on-disk file.
        if let Err(e) = save(settings) {
            log::warn!("Failed to save settings after key migration: {e}");
        }
    }
}

pub fn save(settings: &Settings) -> Result<()> {
    confy::store(APP_NAME, CONFIG_NAME, settings)?;
    Ok(())
}

/// The directory confy stores this app's config in — the home for sidecar state
/// files (e.g. the folder-watch processed-set) that live next to `settings.toml`.
pub fn config_dir() -> Option<std::path::PathBuf> {
    confy::get_configuration_file_path(APP_NAME, CONFIG_NAME)
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// Reads `use_keychain` from the on-disk config. Falls back to `false` on error.
/// Called by `secrets::active_store()` on every secret access — acceptable since
/// secret operations are not on a hot path.
pub fn load_use_keychain() -> bool {
    confy::load::<Settings>(APP_NAME, CONFIG_NAME)
        .map(|s| s.use_keychain)
        .unwrap_or(false)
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
    let helper_path = match find_helper_binary("buddy-sck-helper") {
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

/// Resolve a bundled Swift helper executable by name (e.g. `buddy-sck-helper`,
/// `buddy-speech-helper`). Shared by every helper so the search path lives in
/// one place: next to the running exe first (packaged app / cargo target),
/// then the per-package `.build/{debug,release}` dirs used during `swift build`.
pub fn find_helper_binary(name: &str) -> anyhow::Result<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let candidate = exe
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .join(name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for profile in ["debug", "release"] {
        let candidate = manifest_dir
            .join(name)
            .join(".build")
            .join(profile)
            .join(name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(anyhow::anyhow!(
        "{name} not found. Build it with `swift build --package-path {name}`."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_serde() {
        let original = Settings {
            selected_apps: vec!["com.example.App".to_string()],
            confirmed_model: ModelId::from("whisper-base"),
            ..Default::default()
        };
        let json = serde_json::to_string(&original).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.selected_apps, original.selected_apps);
        assert_eq!(restored.confirmed_model, original.confirmed_model);
    }

    #[test]
    fn default_settings_are_sane() {
        let s = Settings::default();
        assert!(!s.selected_apps.is_empty(), "default must include at least one app");
        assert_eq!(s.confirmed_model.as_str(), "whisper-large-v3-turbo");
        assert!(!s.onboarding_complete, "onboarding must not be complete by default");
        assert_eq!(s.plugin_render, "inline");
    }

    #[test]
    fn legacy_toml_migrates_builtin_engine_choice() {
        // A settings.toml written by the pre-registry app.
        let old = r#"
            selected_apps = ["com.google.Chrome"]
            confirmed_engine = "WhisperTiny"
            onboarding_complete = true
        "#;
        let mut s: Settings = toml::from_str(old).unwrap();
        s.normalize();
        assert_eq!(s.confirmed_model.as_str(), "whisper-tiny");
        assert!(s.onboarding_complete);

        // Re-serializing writes the new field; reading it back round-trips.
        let new_toml = toml::to_string(&s).unwrap();
        assert!(new_toml.contains("confirmed_model"));
        assert!(!new_toml.contains("confirmed_engine"));
        let mut restored: Settings = toml::from_str(&new_toml).unwrap();
        restored.normalize();
        assert_eq!(restored.confirmed_model, s.confirmed_model);
    }

    #[test]
    fn legacy_toml_migrates_custom_whisper() {
        let old = r#"
            selected_apps = []
            confirmed_engine = "CustomWhisper"

            [custom_whisper]
            repo = "ggerganov/whisper.cpp"
            file = "ggml-small.bin"
            label = "Whisper Small"
        "#;
        let mut s: Settings = toml::from_str(old).unwrap();
        s.normalize();
        assert_eq!(s.custom_models.len(), 1);
        assert_eq!(s.custom_models[0].label, "Whisper Small");
        assert_eq!(
            s.confirmed_model,
            crate::models::custom_model_id(&s.custom_models[0])
        );
        assert!(s.custom_whisper.is_none(), "legacy field must be drained");
    }

    #[test]
    fn legacy_custom_engine_without_config_falls_back_to_default() {
        let old = r#"
            selected_apps = []
            confirmed_engine = "CustomWhisper"
        "#;
        let mut s: Settings = toml::from_str(old).unwrap();
        s.normalize();
        assert_eq!(s.confirmed_model.as_str(), DEFAULT_MODEL_ID);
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
    fn legacy_single_folder_watch_migrates_to_one_rule() {
        // A settings.toml from the single-watcher era: one `[folder_watch]` table,
        // no id/name.
        let old = r#"
            selected_apps = []
            confirmed_engine = "WhisperTiny"

            [folder_watch]
            input = "/Users/me/Recordings"
            output = "/Users/me/Transcripts"
            format = "md"
            enabled = true
        "#;
        let mut s: Settings = toml::from_str(old).unwrap();
        s.normalize();

        assert_eq!(s.folder_watch_rules.len(), 1);
        let rule = &s.folder_watch_rules[0];
        assert_eq!(rule.input, "/Users/me/Recordings");
        assert_eq!(rule.output, "/Users/me/Transcripts");
        assert_eq!(rule.format, "md");
        assert!(rule.enabled);
        assert_eq!(rule.name, "Recordings", "name derives from input basename");
        assert!(!rule.id.is_empty(), "a stable id is assigned");
        assert!(s.folder_watch.is_none(), "legacy field must be drained");

        // Re-serializing drops the legacy field and keeps the new list.
        let new_toml = toml::to_string(&s).unwrap();
        assert!(new_toml.contains("folder_watch_rules"));
        let mut restored: Settings = toml::from_str(&new_toml).unwrap();
        restored.normalize();
        assert_eq!(restored.folder_watch_rules.len(), 1);
        assert_eq!(restored.folder_watch_rules[0].id, rule.id);
    }

    #[test]
    fn onboarding_complete_defaults_false_when_missing() {
        // Old config files without the field should default to false.
        let json = r#"{"selected_apps":[],"confirmed_engine":"WhisperTiny"}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(!s.onboarding_complete);
    }
}
