use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use buddy::{
    audio::{pipeline::AudioPipeline, supervisor::SystemAudioStatus},
    engine::{whisper::StubEngine, TranscriptionEngine},
    models::{self, ModelId, ModelSpec, ModelStatus},
    plugins::{load_plugins, PluginConfig, Sidecar},
    settings::Settings,
    transcript::TranscriptEntry,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ModelUiState {
    Ready,
    NeedsDownload,
    Downloading {
        files_done: usize,
        total: usize,
        current: String,
    },
    Error {
        message: String,
    },
}

impl ModelUiState {
    pub fn is_ready(&self) -> bool {
        matches!(self, ModelUiState::Ready)
    }
}

pub struct AppState {
    pub pipeline: Option<AudioPipeline>,
    pub preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    pub confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    pub settings: Settings,
    pub model_states: HashMap<ModelId, ModelUiState>,
    pub is_recording: bool,
    pub is_paused: bool,
    pub system_status: SystemAudioStatus,
    pub entries: Vec<TranscriptEntry>,
    pub plugins: Vec<PluginConfig>,
    pub sidecar: Option<Sidecar>,
    pub shutting_down: Arc<AtomicBool>,
}

// SAFETY: AppState is always accessed through Arc<Mutex<AppState>>. The cpal::Stream
// inside AudioPipeline carries !Send raw pointers for CoreAudio bookkeeping, but those
// are never dereferenced across thread boundaries — the Mutex prevents concurrent access.
unsafe impl Send for AppState {}

/// Loads `spec` into `slot` on a named background thread.
pub fn spawn_engine_load(
    thread_name: &str,
    spec: ModelSpec,
    slot: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
) {
    std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || match buddy::engine::load(&spec) {
            Ok(engine) => {
                *slot.lock().unwrap() = engine;
                log::info!("Engine loaded: {}", spec.id);
            }
            Err(e) => log::error!("Failed to load engine {}: {e}", spec.id),
        })
        .ok();
}

impl AppState {
    pub fn new() -> Self {
        let settings = buddy::settings::load();

        let preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));
        let confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));

        let registry = models::registry(&settings);
        let model_states: HashMap<ModelId, ModelUiState> = registry
            .iter()
            .map(|spec| {
                let state = match models::check_status(spec) {
                    ModelStatus::Ready => ModelUiState::Ready,
                    ModelStatus::NeedsDownload => ModelUiState::NeedsDownload,
                };
                (spec.id.clone(), state)
            })
            .collect();

        let is_ready = |id: &ModelId| {
            model_states.get(id).map(|s| s.is_ready()).unwrap_or(false)
        };

        let moonshine_id = ModelId::from(models::MOONSHINE_TINY_ID);
        if is_ready(&moonshine_id) {
            if let Some(spec) = registry.iter().find(|s| s.id == moonshine_id) {
                spawn_engine_load("moonshine-loader", spec.clone(), Arc::clone(&preview_engine));
            }
        }

        if is_ready(&settings.confirmed_model) {
            if let Some(spec) = registry.iter().find(|s| s.id == settings.confirmed_model) {
                spawn_engine_load("confirmed-loader", spec.clone(), Arc::clone(&confirmed_engine));
            }
        }

        let plugins = load_plugins();

        Self {
            pipeline: None,
            preview_engine,
            confirmed_engine,
            settings,
            model_states,
            is_recording: false,
            is_paused: false,
            system_status: SystemAudioStatus::Disabled,
            entries: Vec::new(),
            plugins,
            sidecar: None,
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }
}
