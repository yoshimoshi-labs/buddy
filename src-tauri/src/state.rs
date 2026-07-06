use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use buddy::{
    audio::{pipeline::AudioPipeline, supervisor::SystemAudioStatus},
    engine::{whisper::StubEngine, TranscriptionEngine},
    models::{self, ModelStatus},
    plugins::{load_plugins, PluginConfig, Sidecar},
    settings::{EngineChoice, Settings},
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
    pub model_states: HashMap<EngineChoice, ModelUiState>,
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

impl AppState {
    pub fn new() -> Self {
        let settings = buddy::settings::load();

        let preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));
        let confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));

        let mut all_choices = vec![
            EngineChoice::WhisperTiny,
            EngineChoice::WhisperBase,
            EngineChoice::WhisperLargeV3Turbo,
            EngineChoice::MoonshineTiny,
        ];
        if settings.custom_whisper.is_some() {
            all_choices.push(EngineChoice::CustomWhisper);
        }

        let model_states: HashMap<EngineChoice, ModelUiState> = all_choices
            .iter()
            .map(|c| {
                let status = if *c == EngineChoice::CustomWhisper {
                    let cfg = settings.custom_whisper.as_ref().expect("CustomWhisper only in all_choices when config is set");
                    models::check_status_custom(cfg)
                } else {
                    models::check_status(c)
                };
                let state = match status {
                    ModelStatus::Ready => ModelUiState::Ready,
                    ModelStatus::NeedsDownload => ModelUiState::NeedsDownload,
                };
                (c.clone(), state)
            })
            .collect();

        if model_states
            .get(&EngineChoice::MoonshineTiny)
            .map(|s| s.is_ready())
            .unwrap_or(false)
        {
            let slot = Arc::clone(&preview_engine);
            std::thread::Builder::new()
                .name("moonshine-loader".into())
                .spawn(move || {
                    use buddy::engine::moonshine::{resolve_moonshine_models, MoonshineEngine};
                    match resolve_moonshine_models("tiny") {
                        Ok(models) => match MoonshineEngine::load(&models, "moonshine-tiny") {
                            Ok(engine) => {
                                *slot.lock().unwrap() = Box::new(engine);
                                log::info!("Moonshine tiny loaded");
                            }
                            Err(e) => log::error!("Failed to load Moonshine: {e}"),
                        },
                        Err(e) => log::error!("Failed to resolve Moonshine models: {e}"),
                    }
                })
                .ok();
        }

        let initial_choice = settings.confirmed_engine.clone();
        if model_states
            .get(&initial_choice)
            .map(|s| s.is_ready())
            .unwrap_or(false)
        {
            let slot = Arc::clone(&confirmed_engine);
            std::thread::Builder::new()
                .name("confirmed-loader".into())
                .spawn(move || match load_engine_for_choice(&initial_choice) {
                    Ok(engine) => {
                        *slot.lock().unwrap() = engine;
                        log::info!("Confirmed engine loaded");
                    }
                    Err(e) => log::error!("Failed to load confirmed engine: {e}"),
                })
                .ok();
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

pub fn load_engine_for_choice(
    choice: &EngineChoice,
) -> anyhow::Result<Box<dyn TranscriptionEngine>> {
    use buddy::engine::{
        moonshine::{resolve_moonshine_models, MoonshineEngine},
        whisper::{resolve_whisper_model, resolve_whisper_model_from_repo, WhisperEngine},
    };
    match choice {
        EngineChoice::WhisperTiny => {
            let path = resolve_whisper_model("tiny")?;
            Ok(Box::new(WhisperEngine::load(&path, "tiny")?))
        }
        EngineChoice::WhisperBase => {
            let path = resolve_whisper_model("base")?;
            Ok(Box::new(WhisperEngine::load(&path, "base")?))
        }
        EngineChoice::WhisperLargeV3Turbo => {
            let path = resolve_whisper_model("large-v3-turbo")?;
            Ok(Box::new(WhisperEngine::load(&path, "large-v3-turbo")?))
        }
        EngineChoice::MoonshineTiny => {
            let m = resolve_moonshine_models("tiny")?;
            Ok(Box::new(MoonshineEngine::load(&m, "moonshine-tiny")?))
        }
        EngineChoice::CustomWhisper => {
            let cfg = buddy::settings::load()
                .custom_whisper
                .ok_or_else(|| anyhow::anyhow!("No custom whisper config saved"))?;
            let path = resolve_whisper_model_from_repo(&cfg.repo, &cfg.file)?;
            Ok(Box::new(WhisperEngine::load(&path, &cfg.label)?))
        }
    }
}
