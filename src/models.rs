use std::path::Path;
use std::sync::mpsc;

use anyhow::Result;
use hf_hub::api::sync::Api;
use hf_hub::{Cache, Repo, RepoType};

use crate::settings::{CustomWhisperConfig, EngineChoice};

/// Whether the model files for a given engine are present in the local hf-hub cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStatus {
    Ready,
    NeedsDownload,
}

/// Description of the files that make up a model.
#[derive(Clone)]
pub struct EngineModelSpec {
    pub repo: String,
    /// Paths relative to the snapshot root that must all be present for `Ready`.
    pub files: Vec<String>,
    /// Rough download size shown before files exist locally.
    pub size_hint: &'static str,
}

/// Per-file progress event sent from `download()` to the UI thread.
pub enum DownloadEvent {
    FileStarted { index: usize, total: usize, filename: String },
    FileDone { index: usize },
    Done,
    Error(String),
}

/// Returns the repo ID, required file list, and approximate size for every built-in `EngineChoice`.
/// Panics for `EngineChoice::CustomWhisper` — use `model_spec_for_custom` instead.
pub fn model_spec(choice: &EngineChoice) -> EngineModelSpec {
    match choice {
        EngineChoice::WhisperTiny => EngineModelSpec {
            repo: "ggerganov/whisper.cpp".to_string(),
            files: vec!["ggml-tiny.bin".to_string()],
            size_hint: "~75 MB",
        },
        EngineChoice::WhisperBase => EngineModelSpec {
            repo: "ggerganov/whisper.cpp".to_string(),
            files: vec!["ggml-base.bin".to_string()],
            size_hint: "~142 MB",
        },
        EngineChoice::WhisperLargeV3Turbo => EngineModelSpec {
            repo: "ggerganov/whisper.cpp".to_string(),
            files: vec!["ggml-large-v3-turbo.bin".to_string()],
            size_hint: "~809 MB",
        },
        EngineChoice::MoonshineTiny => EngineModelSpec {
            repo: "UsefulSensors/moonshine".to_string(),
            files: vec![
                "onnx/tiny/preprocess.onnx".to_string(),
                "onnx/tiny/encode.onnx".to_string(),
                "onnx/tiny/uncached_decode.onnx".to_string(),
                "onnx/tiny/cached_decode.onnx".to_string(),
            ],
            size_hint: "~50 MB",
        },
        EngineChoice::CustomWhisper => {
            panic!("use model_spec_for_custom() for CustomWhisper")
        }
    }
}

/// Builds an `EngineModelSpec` from a `CustomWhisperConfig`.
pub fn model_spec_for_custom(cfg: &CustomWhisperConfig) -> EngineModelSpec {
    EngineModelSpec {
        repo: cfg.repo.clone(),
        files: vec![cfg.file.clone()],
        size_hint: "unknown",
    }
}

/// Checks whether all files in `spec` are present in the given cache root.
pub fn check_status_for_spec(spec: &EngineModelSpec, cache_root: &Path) -> ModelStatus {
    let cache = Cache::new(cache_root.to_path_buf());
    let repo = cache.repo(Repo::new(spec.repo.clone(), RepoType::Model));
    for file in &spec.files {
        if repo.get(file).is_none() {
            return ModelStatus::NeedsDownload;
        }
    }
    ModelStatus::Ready
}

/// Checks whether all model files for `choice` are present in the default hf-hub cache.
/// Never makes a network request.
pub fn check_status(choice: &EngineChoice) -> ModelStatus {
    check_status_with_cache(choice, Cache::default().path())
}

/// Like `check_status` but against an arbitrary cache root — used in tests.
pub fn check_status_with_cache(choice: &EngineChoice, cache_root: &Path) -> ModelStatus {
    check_status_for_spec(&model_spec(choice), cache_root)
}

/// Checks whether the custom whisper model is present in the default hf-hub cache.
pub fn check_status_custom(cfg: &CustomWhisperConfig) -> ModelStatus {
    check_status_for_spec(&model_spec_for_custom(cfg), Cache::default().path())
}

/// Downloads all files described by `spec` and sends per-file progress events on `tx`.
/// Runs synchronously — always call from a background thread.
pub fn download_with_spec(spec: &EngineModelSpec, tx: &mpsc::Sender<DownloadEvent>) -> Result<()> {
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

/// Downloads all model files for `choice` and sends per-file progress events on `tx`.
/// Runs synchronously — always call from a background thread.
pub fn download(choice: &EngineChoice, tx: &mpsc::Sender<DownloadEvent>) -> Result<()> {
    download_with_spec(&model_spec(choice), tx)
}

/// Deletes the hf-hub cache directory described by `spec`.
/// Safe to call even if the model was never downloaded.
pub fn delete_with_spec(spec: &EngineModelSpec) -> Result<()> {
    let cache = Cache::default();
    let folder = format!("models--{}", spec.repo.replace('/', "--"));
    let model_dir = cache.path().join(&folder);
    if model_dir.exists() {
        std::fs::remove_dir_all(&model_dir)?;
        log::info!("Deleted model cache: {}", model_dir.display());
    }
    Ok(())
}

/// Deletes the hf-hub cache directory for `choice`'s repo.
/// Safe to call even if the model was never downloaded.
pub fn delete(choice: &EngineChoice) -> Result<()> {
    delete_with_spec(&model_spec(choice))
}

/// Returns total on-disk bytes used by the cached model, or `None` if not downloaded.
pub fn cached_size_bytes(choice: &EngineChoice) -> Option<u64> {
    if check_status(choice) != ModelStatus::Ready {
        return None;
    }
    let cache = Cache::default();
    let spec = model_spec(choice);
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

    fn make_cached(cache_root: &Path, choice: &EngineChoice) {
        let spec = model_spec(choice);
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
        for choice in [
            EngineChoice::WhisperTiny,
            EngineChoice::WhisperBase,
            EngineChoice::WhisperLargeV3Turbo,
            EngineChoice::MoonshineTiny,
        ] {
            assert_eq!(
                check_status_with_cache(&choice, tmp.path()),
                ModelStatus::NeedsDownload,
                "{choice:?} should be NeedsDownload with empty cache"
            );
        }
    }

    #[test]
    fn ready_when_all_files_present() {
        let tmp = TempDir::new().unwrap();
        for choice in [
            EngineChoice::WhisperTiny,
            EngineChoice::WhisperBase,
            EngineChoice::WhisperLargeV3Turbo,
            EngineChoice::MoonshineTiny,
        ] {
            make_cached(tmp.path(), &choice);
            assert_eq!(
                check_status_with_cache(&choice, tmp.path()),
                ModelStatus::Ready,
                "{choice:?} should be Ready after all files are placed"
            );
        }
    }

    #[test]
    fn partial_files_means_needs_download() {
        let tmp = TempDir::new().unwrap();
        let choice = EngineChoice::MoonshineTiny;
        let spec = model_spec(&choice);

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
            check_status_with_cache(&choice, tmp.path()),
            ModelStatus::NeedsDownload,
            "partial files should still report NeedsDownload"
        );
    }

    #[test]
    fn engine_to_repo_and_file_mapping() {
        let cases: &[(EngineChoice, &str, &str)] = &[
            (EngineChoice::WhisperTiny, "ggerganov/whisper.cpp", "ggml-tiny.bin"),
            (EngineChoice::WhisperBase, "ggerganov/whisper.cpp", "ggml-base.bin"),
            (
                EngineChoice::WhisperLargeV3Turbo,
                "ggerganov/whisper.cpp",
                "ggml-large-v3-turbo.bin",
            ),
            (
                EngineChoice::MoonshineTiny,
                "UsefulSensors/moonshine",
                "onnx/tiny/preprocess.onnx",
            ),
        ];

        for (choice, expected_repo, expected_file) in cases {
            let spec = model_spec(choice);
            assert_eq!(spec.repo, *expected_repo, "wrong repo for {choice:?}");
            assert!(
                spec.files.iter().any(|f| f == expected_file),
                "{choice:?}: expected file '{expected_file}' not found in {:?}",
                spec.files
            );
            assert!(!spec.files.is_empty(), "{choice:?} has no files");
        }
    }
}
