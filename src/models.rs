use std::path::Path;
use std::sync::mpsc;

use anyhow::Result;
use hf_hub::api::sync::Api;
use hf_hub::{Cache, Repo, RepoType};
use serde::{Deserialize, Serialize};

use crate::settings::{CustomWhisperConfig, Settings};

/// Stable string identifier for a model, e.g. "whisper-tiny" or
/// "custom:ggerganov/whisper.cpp:ggml-small.bin". Used as the settings value,
/// the IPC currency, and the key for download/UI state.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelId(String);

impl ModelId {
    pub fn new(s: impl Into<String>) -> Self {
        ModelId(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ModelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for ModelId {
    fn from(s: &str) -> Self {
        ModelId(s.to_string())
    }
}

/// Which engine implementation loads this model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelFamily {
    Whisper,
    Moonshine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelSource {
    Builtin,
    Custom,
}

/// Everything needed to display, download, and load one model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: ModelId,
    pub family: ModelFamily,
    pub display: String,
    /// Human-readable parameter count for the UI, e.g. "39M params".
    pub params: Option<String>,
    pub repo: String,
    /// Paths relative to the snapshot root that must all be present for `Ready`.
    pub files: Vec<String>,
    /// Rough download size shown before files exist locally.
    pub size_hint: String,
    pub source: ModelSource,
}

/// Whether the model files are present in the local hf-hub cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStatus {
    Ready,
    NeedsDownload,
}

/// Per-file progress event sent from `download()` to the UI thread.
pub enum DownloadEvent {
    FileStarted { index: usize, total: usize, filename: String },
    FileDone { index: usize },
    Done,
    Error(String),
}

pub const DEFAULT_MODEL_ID: &str = "whisper-large-v3-turbo";
pub const MOONSHINE_TINY_ID: &str = "moonshine-tiny";

fn whisper_builtin(id: &str, display: &str, params: &str, file: &str, size_hint: &str) -> ModelSpec {
    ModelSpec {
        id: ModelId::from(id),
        family: ModelFamily::Whisper,
        display: display.to_string(),
        params: Some(params.to_string()),
        repo: "ggerganov/whisper.cpp".to_string(),
        files: vec![file.to_string()],
        size_hint: size_hint.to_string(),
        source: ModelSource::Builtin,
    }
}

/// The models every install knows about, in display order.
pub fn builtin_specs() -> Vec<ModelSpec> {
    vec![
        whisper_builtin("whisper-tiny", "Whisper Tiny", "39M params", "ggml-tiny.bin", "~75 MB"),
        whisper_builtin("whisper-base", "Whisper Base", "74M params", "ggml-base.bin", "~142 MB"),
        whisper_builtin(
            DEFAULT_MODEL_ID,
            "Whisper Large v3 Turbo",
            "809M params",
            "ggml-large-v3-turbo.bin",
            "~809 MB",
        ),
        ModelSpec {
            id: ModelId::from(MOONSHINE_TINY_ID),
            family: ModelFamily::Moonshine,
            display: "Moonshine Tiny".to_string(),
            params: Some("27M params".to_string()),
            repo: "UsefulSensors/moonshine".to_string(),
            files: vec![
                "onnx/tiny/preprocess.onnx".to_string(),
                "onnx/tiny/encode.onnx".to_string(),
                "onnx/tiny/uncached_decode.onnx".to_string(),
                "onnx/tiny/cached_decode.onnx".to_string(),
            ],
            size_hint: "~50 MB".to_string(),
            source: ModelSource::Builtin,
        },
    ]
}

/// The id a user-defined config gets. Derived from repo+file so it stays
/// stable across label edits and matches what the settings migration produces.
pub fn custom_model_id(cfg: &CustomWhisperConfig) -> ModelId {
    ModelId::new(format!("custom:{}:{}", cfg.repo, cfg.file))
}

pub fn spec_for_custom(cfg: &CustomWhisperConfig) -> ModelSpec {
    ModelSpec {
        id: custom_model_id(cfg),
        family: ModelFamily::Whisper,
        display: cfg.label.clone(),
        params: cfg.params.clone(),
        repo: cfg.repo.clone(),
        files: vec![cfg.file.clone()],
        size_hint: cfg.size_hint.clone().unwrap_or_else(|| "unknown".to_string()),
        source: ModelSource::Custom,
    }
}

/// All models the app currently knows about: builtins plus the user's custom
/// entries from settings.
pub fn registry(settings: &Settings) -> Vec<ModelSpec> {
    let mut specs = builtin_specs();
    specs.extend(settings.custom_models.iter().map(spec_for_custom));
    specs
}

/// Looks up one model by id in the registry.
pub fn spec_for(settings: &Settings, id: &ModelId) -> Option<ModelSpec> {
    registry(settings).into_iter().find(|s| &s.id == id)
}

/// Checks whether all files in `spec` are present in the given cache root.
pub fn check_status_with_cache(spec: &ModelSpec, cache_root: &Path) -> ModelStatus {
    let cache = Cache::new(cache_root.to_path_buf());
    let repo = cache.repo(Repo::new(spec.repo.clone(), RepoType::Model));
    for file in &spec.files {
        if repo.get(file).is_none() {
            return ModelStatus::NeedsDownload;
        }
    }
    ModelStatus::Ready
}

/// Checks whether all model files for `spec` are present in the default hf-hub cache.
/// Never makes a network request.
pub fn check_status(spec: &ModelSpec) -> ModelStatus {
    check_status_with_cache(spec, Cache::default().path())
}

/// Downloads all files described by `spec` and sends per-file progress events on `tx`.
/// Runs synchronously — always call from a background thread.
pub fn download(spec: &ModelSpec, tx: &mpsc::Sender<DownloadEvent>) -> Result<()> {
    let api = Api::new()?;
    let repo = api.model(spec.repo.clone());
    let total = spec.files.len();

    for (index, filename) in spec.files.iter().enumerate() {
        let _ = tx.send(DownloadEvent::FileStarted {
            index,
            total,
            filename: filename.clone(),
        });
        if let Err(e) = repo.get(filename) {
            let _ = tx.send(DownloadEvent::Error(format!("{filename}: {e}")));
            return Err(e.into());
        }
        let _ = tx.send(DownloadEvent::FileDone { index });
    }

    let _ = tx.send(DownloadEvent::Done);
    Ok(())
}

/// Deletes the hf-hub cache directory for `spec`'s repo.
/// Safe to call even if the model was never downloaded.
pub fn delete(spec: &ModelSpec) -> Result<()> {
    let cache = Cache::default();
    let folder = format!("models--{}", spec.repo.replace('/', "--"));
    let model_dir = cache.path().join(&folder);
    if model_dir.exists() {
        std::fs::remove_dir_all(&model_dir)?;
        log::info!("Deleted model cache: {}", model_dir.display());
    }
    Ok(())
}

/// Returns total on-disk bytes used by the cached model, or `None` if not downloaded.
pub fn cached_size_bytes(spec: &ModelSpec) -> Option<u64> {
    if check_status(spec) != ModelStatus::Ready {
        return None;
    }
    let cache = Cache::default();
    let folder = format!("models--{}", spec.repo.replace('/', "--"));
    Some(dir_size(&cache.path().join(&folder)))
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
    } else {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    }
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else {
                total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_cached(cache_root: &Path, spec: &ModelSpec) {
        let folder = format!("models--{}", spec.repo.replace('/', "--"));
        let hash = "deadbeef";

        let refs_dir = cache_root.join(&folder).join("refs");
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::write(refs_dir.join("main"), hash).unwrap();

        let snap_dir = cache_root.join(&folder).join("snapshots").join(hash);
        for file in &spec.files {
            let dest = snap_dir.join(file);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(&dest, b"dummy").unwrap();
        }
    }

    #[test]
    fn needs_download_when_cache_empty() {
        let tmp = TempDir::new().unwrap();
        for spec in builtin_specs() {
            assert_eq!(
                check_status_with_cache(&spec, tmp.path()),
                ModelStatus::NeedsDownload,
                "{} should be NeedsDownload with empty cache",
                spec.id
            );
        }
    }

    #[test]
    fn ready_when_all_files_present() {
        let tmp = TempDir::new().unwrap();
        for spec in builtin_specs() {
            make_cached(tmp.path(), &spec);
            assert_eq!(
                check_status_with_cache(&spec, tmp.path()),
                ModelStatus::Ready,
                "{} should be Ready after all files are placed",
                spec.id
            );
        }
    }

    #[test]
    fn partial_files_means_needs_download() {
        let tmp = TempDir::new().unwrap();
        let spec = builtin_specs()
            .into_iter()
            .find(|s| s.id.as_str() == MOONSHINE_TINY_ID)
            .unwrap();

        let folder = format!("models--{}", spec.repo.replace('/', "--"));
        let hash = "cafebabe";
        let refs_dir = tmp.path().join(&folder).join("refs");
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::write(refs_dir.join("main"), hash).unwrap();

        // Only create the first of four required ONNX files.
        let snap_dir = tmp.path().join(&folder).join("snapshots").join(hash);
        let first = snap_dir.join(&spec.files[0]);
        std::fs::create_dir_all(first.parent().unwrap()).unwrap();
        std::fs::write(&first, b"dummy").unwrap();

        assert_eq!(
            check_status_with_cache(&spec, tmp.path()),
            ModelStatus::NeedsDownload,
            "partial files should still report NeedsDownload"
        );
    }

    #[test]
    fn builtin_id_to_repo_and_file_mapping() {
        let cases: &[(&str, &str, &str)] = &[
            ("whisper-tiny", "ggerganov/whisper.cpp", "ggml-tiny.bin"),
            ("whisper-base", "ggerganov/whisper.cpp", "ggml-base.bin"),
            ("whisper-large-v3-turbo", "ggerganov/whisper.cpp", "ggml-large-v3-turbo.bin"),
            ("moonshine-tiny", "UsefulSensors/moonshine", "onnx/tiny/preprocess.onnx"),
        ];

        for (id, expected_repo, expected_file) in cases {
            let spec = builtin_specs()
                .into_iter()
                .find(|s| s.id.as_str() == *id)
                .unwrap_or_else(|| panic!("missing builtin {id}"));
            assert_eq!(spec.repo, *expected_repo, "wrong repo for {id}");
            assert!(
                spec.files.iter().any(|f| f == expected_file),
                "{id}: expected file '{expected_file}' not found in {:?}",
                spec.files
            );
            assert!(!spec.files.is_empty(), "{id} has no files");
        }
    }

    #[test]
    fn registry_includes_custom_models() {
        let cfg = CustomWhisperConfig {
            repo: "ggerganov/whisper.cpp".to_string(),
            file: "ggml-small.bin".to_string(),
            label: "Whisper Small".to_string(),
            params: Some("244M params".to_string()),
            size_hint: Some("~500 MB".to_string()),
        };
        let settings = Settings {
            custom_models: vec![cfg.clone()],
            ..Default::default()
        };

        let specs = registry(&settings);
        assert_eq!(specs.len(), builtin_specs().len() + 1);

        let custom = specs.last().unwrap();
        assert_eq!(custom.id, custom_model_id(&cfg));
        assert_eq!(custom.display, "Whisper Small");
        assert_eq!(custom.family, ModelFamily::Whisper);
        assert_eq!(custom.source, ModelSource::Custom);
        assert_eq!(custom.size_hint, "~500 MB");

        assert!(spec_for(&settings, &custom_model_id(&cfg)).is_some());
        assert!(spec_for(&settings, &ModelId::from("nope")).is_none());
    }

    #[test]
    fn custom_id_is_stable_across_label_changes() {
        let mut cfg = CustomWhisperConfig {
            repo: "someone/repo".to_string(),
            file: "model.bin".to_string(),
            label: "A".to_string(),
            params: None,
            size_hint: None,
        };
        let id_a = custom_model_id(&cfg);
        cfg.label = "B".to_string();
        assert_eq!(id_a, custom_model_id(&cfg));
    }
}
