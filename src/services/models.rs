//! The only place transcription engines are loaded.
//!
//! Owns the model registry state map and download jobs. Engines are *not* held
//! resident: a model only occupies memory while transcription is running, so it
//! is loaded on demand at recording / file-batch start (`load_recording_engines`
//! / `load_confirmed_engine`) and dropped by the caller when the work finishes.
//! Model lifecycle events go out on their own `model-progress` / `model-ready` /
//! `model-error` channels — a different lifecycle from `session-event`, consumed
//! only by Settings.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::engine::whisper::StubEngine;
use crate::engine::TranscriptionEngine;
use crate::models::{
    self, DownloadEvent, ModelId, ModelSource, ModelSpec, ModelStatus, DEFAULT_MODEL_ID,
};
use crate::settings::CustomWhisperConfig;

use super::{EventSink, SettingsService};

type EngineSlot = Arc<Mutex<Box<dyn TranscriptionEngine>>>;

// ─── UI state & payloads ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ModelUiState {
    Ready,
    NeedsDownload,
    Downloading { files_done: usize, total: usize, current: String },
    Error { message: String },
}

impl ModelUiState {
    pub fn is_ready(&self) -> bool {
        matches!(self, ModelUiState::Ready)
    }
}

#[derive(Serialize, Clone)]
pub struct ModelStateEntry {
    pub id: ModelId,
    pub display: String,
    pub params: Option<String>,
    pub size_hint: String,
    pub source: ModelSource,
    pub state: ModelUiState,
}

#[derive(Serialize, Clone)]
struct ModelProgressPayload {
    model_id: ModelId,
    files_done: usize,
    total: usize,
    current_file: String,
}

#[derive(Serialize, Clone)]
struct ModelIdPayload {
    model_id: ModelId,
}

#[derive(Serialize, Clone)]
struct ModelErrorPayload {
    model_id: ModelId,
    message: String,
}

// ─── service ─────────────────────────────────────────────────────────────────

pub struct ModelService {
    settings: Arc<SettingsService>,
    sink: Arc<dyn EventSink>,
    states: Arc<Mutex<HashMap<ModelId, ModelUiState>>>,
}

impl ModelService {
    pub fn new(settings: Arc<SettingsService>, sink: Arc<dyn EventSink>) -> Self {
        let current = settings.get();

        let states: HashMap<ModelId, ModelUiState> = models::registry(&current)
            .iter()
            .map(|spec| {
                let state = match models::check_status(spec) {
                    ModelStatus::Ready => ModelUiState::Ready,
                    ModelStatus::NeedsDownload => ModelUiState::NeedsDownload,
                };
                (spec.id.clone(), state)
            })
            .collect();

        Self {
            settings,
            sink,
            states: Arc::new(Mutex::new(states)),
        }
    }

    /// Load the engines a live recording needs, freshly, into new slots the
    /// caller owns: the confirmed engine (required) plus the preview engine when
    /// previews are enabled (best-effort — a preview load failure falls back to
    /// the stub so recording still proceeds). The models are freed when the
    /// returned slots are dropped, i.e. when recording stops.
    pub fn load_recording_engines(&self) -> Result<(EngineSlot, EngineSlot), String> {
        let current = self.settings.get();
        let confirmed = self.load_model(&current.confirmed_model)?;
        let preview: Box<dyn TranscriptionEngine> = if current.allow_preview {
            match self.load_model(&current.preview_model) {
                Ok(engine) => engine,
                Err(e) => {
                    log::warn!("Preview engine load failed, continuing without preview: {e}");
                    Box::new(StubEngine)
                }
            }
        } else {
            Box::new(StubEngine)
        };
        Ok((Arc::new(Mutex::new(preview)), Arc::new(Mutex::new(confirmed))))
    }

    /// Load just the confirmed engine, for a file-transcription batch. The model
    /// is freed when the caller drops the returned engine, i.e. when the batch
    /// finishes.
    pub fn load_confirmed_engine(&self) -> Result<Box<dyn TranscriptionEngine>, String> {
        self.load_model(&self.settings.get().confirmed_model)
    }

    /// Resolve and load `model_id` into a fresh engine. Blocking (Metal load) —
    /// call from a background/command thread. Fails fast if the model isn't
    /// downloaded rather than silently kicking off a long download.
    fn load_model(&self, model_id: &ModelId) -> Result<Box<dyn TranscriptionEngine>, String> {
        let spec = models::spec_for(&self.settings.get(), model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;
        let ready = self
            .states
            .lock()
            .unwrap()
            .get(model_id)
            .map(|s| s.is_ready())
            .unwrap_or(false);
        if !ready {
            return Err(format!("Model {model_id} is not downloaded"));
        }
        log::info!("Loading engine {model_id}…");
        crate::engine::load(&spec).map_err(|e| e.to_string())
    }

    /// The registry projected to UI rows, with each model's current state.
    pub fn list(&self) -> Vec<ModelStateEntry> {
        let states = self.states.lock().unwrap();
        models::registry(&self.settings.get())
            .into_iter()
            .map(|spec| {
                let state = states
                    .get(&spec.id)
                    .cloned()
                    .unwrap_or(ModelUiState::NeedsDownload);
                ModelStateEntry {
                    id: spec.id,
                    display: spec.display,
                    params: spec.params,
                    size_hint: spec.size_hint,
                    source: spec.source,
                    state,
                }
            })
            .collect()
    }

    pub fn download(&self, model_id: ModelId) -> Result<(), String> {
        let spec = models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        {
            let mut states = self.states.lock().unwrap();
            if matches!(states.get(&model_id), Some(ModelUiState::Downloading { .. })) {
                return Ok(());
            }
            states.insert(
                model_id.clone(),
                ModelUiState::Downloading { files_done: 0, total: spec.files.len(), current: String::new() },
            );
        }

        self.spawn_download_job(spec);
        Ok(())
    }

    pub fn save_custom(&self, cfg: CustomWhisperConfig) -> Result<(), String> {
        let spec = models::spec_for_custom(&cfg);

        self.settings.update(|s| {
            // Replace an existing entry for the same repo+file (label/meta
            // edits), otherwise append.
            match s
                .custom_models
                .iter_mut()
                .find(|c| models::custom_model_id(c) == spec.id)
            {
                Some(existing) => *existing = cfg.clone(),
                None => s.custom_models.push(cfg.clone()),
            }
        })?;

        self.states.lock().unwrap().insert(
            spec.id.clone(),
            ModelUiState::Downloading { files_done: 0, total: spec.files.len(), current: String::new() },
        );

        self.spawn_download_job(spec);
        Ok(())
    }

    pub fn delete(&self, model_id: ModelId) -> Result<(), String> {
        let spec = models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;
        models::delete(&spec).map_err(|e| e.to_string())?;

        self.states
            .lock()
            .unwrap()
            .insert(model_id.clone(), ModelUiState::NeedsDownload);
        Ok(())
    }

    /// Make `model_id` the preview model and persist it. The new model is loaded
    /// lazily at the next recording start, so there is nothing to load here.
    pub fn swap_preview(&self, model_id: ModelId) -> Result<(), String> {
        models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        if let Err(e) = self.settings.update(|s| s.preview_model = model_id.clone()) {
            log::error!("Failed to save settings after preview swap: {e}");
        }
        Ok(())
    }

    pub fn remove_custom(&self, model_id: ModelId) -> Result<(), String> {
        let spec = models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;
        if spec.source != ModelSource::Custom {
            return Err(format!("Not a custom model: {model_id}"));
        }
        models::delete(&spec).map_err(|e| e.to_string())?;

        self.states.lock().unwrap().remove(&model_id);

        self.settings.update(|s| {
            s.custom_models
                .retain(|c| models::custom_model_id(c) != model_id);
            if s.confirmed_model == model_id {
                s.confirmed_model = ModelId::from(DEFAULT_MODEL_ID);
            }
        })?;
        Ok(())
    }

    /// Make `model_id` the confirmed model and persist it. The new model is
    /// loaded lazily at the next recording / file-batch start, so there is
    /// nothing to load here.
    pub fn swap(&self, model_id: ModelId) -> Result<(), String> {
        models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        if let Err(e) = self.settings.update(|s| s.confirmed_model = model_id.clone()) {
            log::error!("Failed to save settings after engine swap: {e}");
        }
        Ok(())
    }

    fn spawn_download_job(&self, spec: ModelSpec) {
        let model_id = spec.id.clone();
        let states = Arc::clone(&self.states);
        let sink = Arc::clone(&self.sink);

        std::thread::Builder::new()
            .name(format!("download-{model_id}"))
            .spawn(move || {
                let (inner_tx, inner_rx) = mpsc::channel::<DownloadEvent>();
                let spec_dl = spec.clone();
                std::thread::spawn(move || {
                    if let Err(e) = models::download(&spec_dl, &inner_tx) {
                        let _ = inner_tx.send(DownloadEvent::Error(e.to_string()));
                    }
                });

                for event in inner_rx {
                    match event {
                        DownloadEvent::FileStarted { index, total, filename } => {
                            emit_progress(&sink, &model_id, index, total, &filename);
                            states.lock().unwrap().insert(
                                model_id.clone(),
                                ModelUiState::Downloading {
                                    files_done: index,
                                    total,
                                    current: filename,
                                },
                            );
                        }
                        DownloadEvent::FileDone { index } => {
                            let mut s = states.lock().unwrap();
                            if let Some(ModelUiState::Downloading { total, current, .. }) =
                                s.get(&model_id)
                            {
                                let total = *total;
                                let current = current.clone();
                                emit_progress(&sink, &model_id, index + 1, total, &current);
                                s.insert(
                                    model_id.clone(),
                                    ModelUiState::Downloading {
                                        files_done: index + 1,
                                        total,
                                        current,
                                    },
                                );
                            }
                        }
                        DownloadEvent::Done => {
                            states
                                .lock()
                                .unwrap()
                                .insert(model_id.clone(), ModelUiState::Ready);
                            sink.emit_json(
                                "model-ready",
                                serde_json::to_value(ModelIdPayload { model_id: model_id.clone() })
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            // No eager engine load: the model is loaded on demand
                            // at the next recording / file-batch start.
                        }
                        DownloadEvent::Error(msg) => {
                            log::error!("Download error for {model_id}: {msg}");
                            states.lock().unwrap().insert(
                                model_id.clone(),
                                ModelUiState::Error { message: msg.clone() },
                            );
                            sink.emit_json(
                                "model-error",
                                serde_json::to_value(ModelErrorPayload {
                                    model_id: model_id.clone(),
                                    message: msg,
                                })
                                .unwrap_or(serde_json::Value::Null),
                            );
                        }
                    }
                }
            })
            .ok();
    }
}

fn emit_progress(
    sink: &Arc<dyn EventSink>,
    model_id: &ModelId,
    files_done: usize,
    total: usize,
    current_file: &str,
) {
    sink.emit_json(
        "model-progress",
        serde_json::to_value(ModelProgressPayload {
            model_id: model_id.clone(),
            files_done,
            total,
            current_file: current_file.to_string(),
        })
        .unwrap_or(serde_json::Value::Null),
    );
}
