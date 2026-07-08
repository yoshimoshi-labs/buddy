//! The only place transcription engines are loaded.
//!
//! Owns the model registry state map, the two engine slots (preview /
//! confirmed), and download jobs. Model lifecycle events go out on their own
//! `model-progress` / `model-ready` / `model-error` channels — a different
//! lifecycle from `session-event`, consumed only by Settings.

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
    preview_engine: EngineSlot,
    confirmed_engine: EngineSlot,
}

impl ModelService {
    pub fn new(settings: Arc<SettingsService>, sink: Arc<dyn EventSink>) -> Self {
        let current = settings.get();

        let preview_engine: EngineSlot = Arc::new(Mutex::new(Box::new(StubEngine)));
        let confirmed_engine: EngineSlot = Arc::new(Mutex::new(Box::new(StubEngine)));

        let registry = models::registry(&current);
        let states: HashMap<ModelId, ModelUiState> = registry
            .iter()
            .map(|spec| {
                let state = match models::check_status(spec) {
                    ModelStatus::Ready => ModelUiState::Ready,
                    ModelStatus::NeedsDownload => ModelUiState::NeedsDownload,
                };
                (spec.id.clone(), state)
            })
            .collect();

        let is_ready = |id: &ModelId| states.get(id).map(|s| s.is_ready()).unwrap_or(false);

        if current.allow_preview && is_ready(&current.preview_model) {
            if let Some(spec) = registry.iter().find(|s| s.id == current.preview_model) {
                spawn_engine_load("preview-loader", spec.clone(), Arc::clone(&preview_engine));
            }
        }
        if is_ready(&current.confirmed_model) {
            if let Some(spec) = registry.iter().find(|s| s.id == current.confirmed_model) {
                spawn_engine_load("confirmed-loader", spec.clone(), Arc::clone(&confirmed_engine));
            }
        }

        Self {
            settings,
            sink,
            states: Arc::new(Mutex::new(states)),
            preview_engine,
            confirmed_engine,
        }
    }

    /// The engine slots the recording pipeline transcribes with.
    pub fn engines(&self) -> (EngineSlot, EngineSlot) {
        (Arc::clone(&self.preview_engine), Arc::clone(&self.confirmed_engine))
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

        let current = self.settings.get();
        if model_id == current.confirmed_model {
            *self.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
        }
        if model_id == current.preview_model {
            *self.preview_engine.lock().unwrap() = Box::new(StubEngine);
        }
        Ok(())
    }

    /// React to the `allow_preview` setting changing. When disabled, unload the
    /// preview engine to free memory; when enabled, load the current preview
    /// model into the slot if it is downloaded. Reuses the same load path as
    /// startup and `swap_preview` (`spawn_engine_load` → `crate::engine::load`),
    /// so it is engine-family agnostic.
    pub fn set_allow_preview(&self, enabled: bool) {
        if !enabled {
            *self.preview_engine.lock().unwrap() = Box::new(StubEngine);
            log::info!("Preview disabled — preview engine unloaded");
            return;
        }

        let current = self.settings.get();
        let ready = self
            .states
            .lock()
            .unwrap()
            .get(&current.preview_model)
            .map(|s| s.is_ready())
            .unwrap_or(false);
        if !ready {
            return;
        }
        if let Some(spec) = models::spec_for(&current, &current.preview_model) {
            spawn_engine_load("preview-loader", spec, Arc::clone(&self.preview_engine));
        }
    }

    /// Make `model_id` the preview model, persist it, and load it into the
    /// preview slot on a background thread. Emits `preview-swap-done` when done.
    pub fn swap_preview(&self, model_id: ModelId) -> Result<(), String> {
        let spec = models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        if let Err(e) = self.settings.update(|s| s.preview_model = model_id.clone()) {
            log::error!("Failed to save settings after preview swap: {e}");
        }

        let preview_slot = Arc::clone(&self.preview_engine);
        let sink = Arc::clone(&self.sink);
        std::thread::Builder::new()
            .name("preview-swap".into())
            .spawn(move || {
                match crate::engine::load(&spec) {
                    Ok(new_engine) => {
                        *preview_slot.lock().unwrap() = new_engine;
                        log::info!("Preview engine swapped to {}", spec.id);
                    }
                    Err(e) => log::error!("Preview swap failed: {e}"),
                }
                sink.emit_json("preview-swap-done", serde_json::Value::Null);
            })
            .map_err(|e| e.to_string())?;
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

        let reset_confirmed = self.settings.update(|s| {
            s.custom_models
                .retain(|c| models::custom_model_id(c) != model_id);
            if s.confirmed_model == model_id {
                s.confirmed_model = ModelId::from(DEFAULT_MODEL_ID);
                true
            } else {
                false
            }
        })?;

        if reset_confirmed {
            *self.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
        }
        Ok(())
    }

    /// Make `model_id` the confirmed model, persist it, and load it into the
    /// confirmed slot on a background thread. Emits `engine-swap-done` when the
    /// load finishes.
    pub fn swap(&self, model_id: ModelId) -> Result<(), String> {
        let spec = models::spec_for(&self.settings.get(), &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        if let Err(e) = self.settings.update(|s| s.confirmed_model = model_id.clone()) {
            log::error!("Failed to save settings after engine swap: {e}");
        }

        let confirmed_slot = Arc::clone(&self.confirmed_engine);
        let sink = Arc::clone(&self.sink);
        std::thread::Builder::new()
            .name("engine-swap".into())
            .spawn(move || {
                match crate::engine::load(&spec) {
                    Ok(new_engine) => {
                        *confirmed_slot.lock().unwrap() = new_engine;
                        log::info!("Confirmed engine swapped to {}", spec.id);
                    }
                    Err(e) => log::error!("Engine swap failed: {e}"),
                }
                sink.emit_json("engine-swap-done", serde_json::Value::Null);
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn spawn_download_job(&self, spec: ModelSpec) {
        let model_id = spec.id.clone();
        let states = Arc::clone(&self.states);
        let sink = Arc::clone(&self.sink);
        let settings = Arc::clone(&self.settings);
        let preview_slot = Arc::clone(&self.preview_engine);
        let confirmed_slot = Arc::clone(&self.confirmed_engine);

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

                            let current = settings.get();
                            if model_id == current.preview_model {
                                spawn_engine_load(
                                    "preview-loader",
                                    spec.clone(),
                                    Arc::clone(&preview_slot),
                                );
                            }
                            let confirmed_id = current.confirmed_model;
                            if model_id == confirmed_id {
                                spawn_engine_load(
                                    "confirmed-loader",
                                    spec.clone(),
                                    Arc::clone(&confirmed_slot),
                                );
                            }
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

/// Loads `spec` into `slot` on a named background thread.
pub fn spawn_engine_load(thread_name: &str, spec: ModelSpec, slot: EngineSlot) {
    std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || match crate::engine::load(&spec) {
            Ok(engine) => {
                *slot.lock().unwrap() = engine;
                log::info!("Engine loaded: {}", spec.id);
            }
            Err(e) => log::error!("Failed to load engine {}: {e}", spec.id),
        })
        .ok();
}
