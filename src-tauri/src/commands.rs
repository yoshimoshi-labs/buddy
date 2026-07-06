use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use buddy::{
    engine::whisper::StubEngine,
    models::{self, DownloadEvent},
    plugins::{LineSelection, LLMThread, PluginConfig, ProviderFactory, Sidecar},
    settings::{self, CustomWhisperConfig, EngineChoice, RunningApp, Settings},
    transcript::{self, upsert_entry, EntryState, TranscriptEntry},
};

use crate::state::{load_engine_for_choice, AppState, ModelUiState};

// ─── payload types ───────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
pub struct TranscriptEntryPayload {
    pub utterance_id: String,
    pub speaker: String,
    pub text: String,
    pub state: String,
    pub timestamp_ms: u64,
}

impl From<&TranscriptEntry> for TranscriptEntryPayload {
    fn from(e: &TranscriptEntry) -> Self {
        use std::time::UNIX_EPOCH;
        Self {
            utterance_id: e.utterance_id.to_string(),
            speaker: e.speaker.to_string(),
            text: e.text.clone(),
            state: match e.state {
                EntryState::Provisional => "provisional".to_string(),
                EntryState::Confirmed => "confirmed".to_string(),
            },
            timestamp_ms: e
                .timestamp
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ModelProgressPayload {
    pub choice: EngineChoice,
    pub files_done: usize,
    pub total: usize,
    pub current_file: String,
}

#[derive(Serialize, Clone)]
pub struct ModelReadyPayload {
    pub choice: EngineChoice,
}

#[derive(Serialize, Clone)]
pub struct ModelErrorPayload {
    pub choice: EngineChoice,
    pub message: String,
}

#[derive(Serialize, Clone)]
pub struct ModelStateEntry {
    pub choice: EngineChoice,
    pub state: ModelUiState,
    pub size_hint: String,
}

// ─── commands ────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<Mutex<AppState>>>) -> Settings {
    state.lock().unwrap().settings.clone()
}

#[tauri::command]
pub fn save_settings(
    state: State<'_, Arc<Mutex<AppState>>>,
    new_settings: Settings,
) -> Result<(), String> {
    settings::save(&new_settings).map_err(|e| e.to_string())?;
    state.lock().unwrap().settings = new_settings;
    Ok(())
}

#[tauri::command]
pub fn list_running_apps() -> Vec<RunningApp> {
    settings::list_running_apps()
}

#[tauri::command]
pub fn start_recording(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<(), String> {
    let (preview_engine, confirmed_engine, selected_apps) = {
        let s = state.lock().unwrap();
        if s.is_recording {
            return Err("Already recording".to_string());
        }
        (
            Arc::clone(&s.preview_engine),
            Arc::clone(&s.confirmed_engine),
            s.settings.selected_apps.clone(),
        )
    };

    let (transcript_tx, transcript_rx) = mpsc::channel::<TranscriptEntry>();

    let (pipeline, status_rx) = buddy::audio::pipeline::AudioPipeline::start(
        transcript_tx,
        preview_engine,
        confirmed_engine,
        selected_apps,
    )
    .map_err(|e| e.to_string())?;

    {
        let mut s = state.lock().unwrap();
        s.pipeline = Some(pipeline);
        s.sidecar = Some(Sidecar::new_in_memory());
        s.is_recording = true;
    }

    // Transcript listener — runs until pipeline stops and transcript_rx closes
    let state_t = Arc::clone(&*state);
    let app_t = app_handle.clone();
    std::thread::Builder::new()
        .name("transcript-listener".into())
        .spawn(move || {
            for entry in transcript_rx {
                let payload = TranscriptEntryPayload::from(&entry);
                app_t.emit("transcript-entry", &payload).ok();
                upsert_entry(&mut state_t.lock().unwrap().entries, entry);
            }
        })
        .map_err(|e| e.to_string())?;

    // Status listener — runs until pipeline stops and status_rx closes
    let state_s = Arc::clone(&*state);
    let app_s = app_handle.clone();
    std::thread::Builder::new()
        .name("status-listener".into())
        .spawn(move || {
            use buddy::audio::supervisor::SystemAudioStatus;
            for status in status_rx {
                let status_str = match &status {
                    SystemAudioStatus::Running => "running",
                    SystemAudioStatus::Reconnecting => "reconnecting",
                    SystemAudioStatus::MicOnly => "mic_only",
                    SystemAudioStatus::Disabled => "disabled",
                };
                app_s.emit("system-audio-status", status_str).ok();
                state_s.lock().unwrap().system_status = status;
            }
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub fn pause_recording(state: State<'_, Arc<Mutex<AppState>>>) -> Result<(), String> {
    let s = state.lock().unwrap();
    if !s.is_recording || s.is_paused {
        return Ok(());
    }
    if let Some(p) = &s.pipeline {
        p.pause();
    }
    drop(s);
    state.lock().unwrap().is_paused = true;
    Ok(())
}

#[tauri::command]
pub fn resume_recording(state: State<'_, Arc<Mutex<AppState>>>) -> Result<(), String> {
    let s = state.lock().unwrap();
    if !s.is_recording || !s.is_paused {
        return Ok(());
    }
    if let Some(p) = &s.pipeline {
        p.resume();
    }
    drop(s);
    state.lock().unwrap().is_paused = false;
    Ok(())
}

#[tauri::command]
pub fn stop_recording(state: State<'_, Arc<Mutex<AppState>>>) -> Result<Option<String>, String> {
    let pipeline = {
        let mut s = state.lock().unwrap();
        if !s.is_recording {
            return Err("Not recording".to_string());
        }
        s.is_recording = false;
        s.is_paused = false;
        s.pipeline.take()
    };

    // Stop pipeline outside the lock so listener threads can still write entries
    if let Some(p) = pipeline {
        p.stop();
    }

    let mut s = state.lock().unwrap();
    s.system_status = buddy::audio::supervisor::SystemAudioStatus::Disabled;

    // Auto-export if the setting is enabled
    if s.settings.auto_export {
        let text: String = s.entries.iter().map(transcript::format_line).collect();
        if !text.is_empty() {
            match transcript::write_to_default_location(&text) {
                Ok(path) => {
                    if let Some(ref sidecar) = s.sidecar {
                        if let Err(e) = Sidecar::write_threads_to(sidecar.threads(), &path) {
                            log::error!("sidecar write on auto-export failed: {e}");
                        }
                    }
                    return Ok(Some(path.to_string_lossy().to_string()));
                }
                Err(e) => {
                    log::error!("auto-export failed: {e}");
                    return Err(format!("Auto-export failed: {e}"));
                }
            }
        }
    }

    Ok(None)
}

#[tauri::command]
pub fn get_model_states(state: State<'_, Arc<Mutex<AppState>>>) -> Vec<ModelStateEntry> {
    let s = state.lock().unwrap();
    let builtin = [
        EngineChoice::WhisperTiny,
        EngineChoice::WhisperBase,
        EngineChoice::WhisperLargeV3Turbo,
        EngineChoice::MoonshineTiny,
    ];
    let mut entries: Vec<ModelStateEntry> = builtin
        .iter()
        .map(|c| {
            let model_state = s
                .model_states
                .get(c)
                .cloned()
                .unwrap_or(ModelUiState::NeedsDownload);
            ModelStateEntry {
                choice: c.clone(),
                state: model_state,
                size_hint: models::model_spec(c).size_hint.to_string(),
            }
        })
        .collect();

    if let Some(cfg) = &s.settings.custom_whisper {
        let spec = models::model_spec_for_custom(cfg);
        let model_state = s
            .model_states
            .get(&EngineChoice::CustomWhisper)
            .cloned()
            .unwrap_or(ModelUiState::NeedsDownload);
        entries.push(ModelStateEntry {
            choice: EngineChoice::CustomWhisper,
            state: model_state,
            size_hint: cfg.size_hint.clone().unwrap_or_else(|| spec.size_hint.to_string()),
        });
    }

    entries
}

fn spawn_download_job(
    app_handle: AppHandle,
    state_arc: Arc<Mutex<AppState>>,
    choice: EngineChoice,
    spec: models::EngineModelSpec,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name(format!("download-{choice:?}"))
        .spawn(move || {
            let (inner_tx, inner_rx) = mpsc::channel::<DownloadEvent>();
            let spec_dl = spec.clone();
            std::thread::spawn(move || {
                if let Err(e) = models::download_with_spec(&spec_dl, &inner_tx) {
                    let _ = inner_tx.send(DownloadEvent::Error(e.to_string()));
                }
            });

            for event in inner_rx {
                match event {
                    DownloadEvent::FileStarted { index, total, filename } => {
                        let payload = ModelProgressPayload {
                            choice: choice.clone(),
                            files_done: index,
                            total,
                            current_file: filename.clone(),
                        };
                        app_handle.emit("model-progress", &payload).ok();
                        state_arc.lock().unwrap().model_states.insert(
                            choice.clone(),
                            ModelUiState::Downloading {
                                files_done: index,
                                total,
                                current: filename,
                            },
                        );
                    }
                    DownloadEvent::FileDone { index } => {
                        let mut s = state_arc.lock().unwrap();
                        if let Some(ModelUiState::Downloading { total, current, .. }) =
                            s.model_states.get(&choice)
                        {
                            let total = *total;
                            let current = current.clone();
                            let payload = ModelProgressPayload {
                                choice: choice.clone(),
                                files_done: index + 1,
                                total,
                                current_file: current.clone(),
                            };
                            app_handle.emit("model-progress", &payload).ok();
                            s.model_states.insert(
                                choice.clone(),
                                ModelUiState::Downloading {
                                    files_done: index + 1,
                                    total,
                                    current,
                                },
                            );
                        }
                    }
                    DownloadEvent::Done => {
                        state_arc
                            .lock()
                            .unwrap()
                            .model_states
                            .insert(choice.clone(), ModelUiState::Ready);
                        app_handle
                            .emit("model-ready", ModelReadyPayload { choice: choice.clone() })
                            .ok();

                        let (confirmed_choice, preview_slot, confirmed_slot) = {
                            let s = state_arc.lock().unwrap();
                            (
                                s.settings.confirmed_engine.clone(),
                                Arc::clone(&s.preview_engine),
                                Arc::clone(&s.confirmed_engine),
                            )
                        };

                        if choice == EngineChoice::MoonshineTiny {
                            std::thread::spawn(move || {
                                use buddy::engine::moonshine::{
                                    resolve_moonshine_models, MoonshineEngine,
                                };
                                match resolve_moonshine_models("tiny") {
                                    Ok(m) => match MoonshineEngine::load(&m, "moonshine-tiny") {
                                        Ok(e) => {
                                            *preview_slot.lock().unwrap() = Box::new(e);
                                        }
                                        Err(e) => log::error!("Moonshine load failed: {e}"),
                                    },
                                    Err(e) => log::error!("Moonshine resolve failed: {e}"),
                                }
                            });
                        } else if choice == confirmed_choice {
                            std::thread::spawn(move || {
                                match load_engine_for_choice(&confirmed_choice) {
                                    Ok(e) => {
                                        *confirmed_slot.lock().unwrap() = e;
                                    }
                                    Err(e) => {
                                        log::error!("Confirmed engine load failed: {e}");
                                    }
                                }
                            });
                        }
                    }
                    DownloadEvent::Error(msg) => {
                        log::error!("Download error for {choice:?}: {msg}");
                        state_arc.lock().unwrap().model_states.insert(
                            choice.clone(),
                            ModelUiState::Error { message: msg.clone() },
                        );
                        app_handle
                            .emit(
                                "model-error",
                                ModelErrorPayload { choice: choice.clone(), message: msg },
                            )
                            .ok();
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub fn download_model(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    choice: EngineChoice,
) -> Result<(), String> {
    let spec = if choice == EngineChoice::CustomWhisper {
        let s = state.lock().unwrap();
        let cfg = s
            .settings
            .custom_whisper
            .as_ref()
            .ok_or("No custom whisper config saved")?
            .clone();
        models::model_spec_for_custom(&cfg)
    } else {
        models::model_spec(&choice)
    };

    {
        let s = state.lock().unwrap();
        if matches!(s.model_states.get(&choice), Some(ModelUiState::Downloading { .. })) {
            return Ok(());
        }
    }

    {
        let mut s = state.lock().unwrap();
        s.model_states.insert(
            choice.clone(),
            ModelUiState::Downloading {
                files_done: 0,
                total: spec.files.len(),
                current: String::new(),
            },
        );
    }

    spawn_download_job(app_handle, Arc::clone(&*state), choice, spec)
}

#[tauri::command]
pub fn save_custom_whisper(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    repo: String,
    file: String,
    label: String,
    params: Option<String>,
    size_hint: Option<String>,
) -> Result<(), String> {
    let cfg = CustomWhisperConfig { repo, file, label, params, size_hint };
    let spec = models::model_spec_for_custom(&cfg);

    {
        let mut s = state.lock().unwrap();
        s.settings.custom_whisper = Some(cfg);
        settings::save(&s.settings).map_err(|e| e.to_string())?;
        s.model_states.insert(
            EngineChoice::CustomWhisper,
            ModelUiState::Downloading {
                files_done: 0,
                total: spec.files.len(),
                current: String::new(),
            },
        );
    }

    spawn_download_job(app_handle, Arc::clone(&*state), EngineChoice::CustomWhisper, spec)
}

#[tauri::command]
pub fn delete_model(
    state: State<'_, Arc<Mutex<AppState>>>,
    choice: EngineChoice,
) -> Result<(), String> {
    if choice == EngineChoice::CustomWhisper {
        let cfg = {
            let s = state.lock().unwrap();
            s.settings.custom_whisper.clone()
        };
        if let Some(cfg) = cfg {
            let spec = models::model_spec_for_custom(&cfg);
            models::delete_with_spec(&spec).map_err(|e| e.to_string())?;
        }
    } else {
        models::delete(&choice).map_err(|e| e.to_string())?;
    }

    let mut s = state.lock().unwrap();
    s.model_states.insert(choice.clone(), ModelUiState::NeedsDownload);

    if choice == s.settings.confirmed_engine {
        *s.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
    }
    if choice == EngineChoice::MoonshineTiny {
        *s.preview_engine.lock().unwrap() = Box::new(StubEngine);
    }

    Ok(())
}

#[tauri::command]
pub fn remove_custom_whisper(
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<(), String> {
    let cfg = {
        let s = state.lock().unwrap();
        s.settings.custom_whisper.clone()
    };
    if let Some(cfg) = cfg {
        let spec = models::model_spec_for_custom(&cfg);
        models::delete_with_spec(&spec).map_err(|e| e.to_string())?;
    }

    let mut s = state.lock().unwrap();
    s.settings.custom_whisper = None;
    settings::save(&s.settings).map_err(|e| e.to_string())?;
    s.model_states.remove(&EngineChoice::CustomWhisper);

    if s.settings.confirmed_engine == EngineChoice::CustomWhisper {
        s.settings.confirmed_engine = EngineChoice::WhisperLargeV3Turbo;
        settings::save(&s.settings).map_err(|e| e.to_string())?;
        *s.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
    }

    Ok(())
}

#[tauri::command]
pub fn swap_engine(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    choice: EngineChoice,
) -> Result<(), String> {
    let confirmed_slot = {
        let mut s = state.lock().unwrap();
        s.settings.confirmed_engine = choice.clone();
        if let Err(e) = settings::save(&s.settings) {
            log::error!("Failed to save settings after engine swap: {e}");
        }
        Arc::clone(&s.confirmed_engine)
    };

    let choice_s = choice.clone();
    std::thread::Builder::new()
        .name("engine-swap".into())
        .spawn(move || {
            match load_engine_for_choice(&choice_s) {
                Ok(new_engine) => {
                    *confirmed_slot.lock().unwrap() = new_engine;
                    log::info!("Confirmed engine swapped to {choice_s:?}");
                }
                Err(e) => log::error!("Engine swap failed: {e}"),
            }
            app_handle.emit("engine-swap-done", ()).ok();
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn export_transcript(
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<Option<String>, String> {
    let (text, sidecar_threads) = {
        let s = state.lock().unwrap();
        let text: String = s.entries.iter().map(transcript::format_line).collect();
        let threads = s.sidecar.as_ref().map(|sc| sc.threads().to_vec()).unwrap_or_default();
        (text, threads)
    };

    if text.is_empty() {
        return Ok(None);
    }

    let handle = rfd::AsyncFileDialog::new()
        .add_filter("Text", &["txt"])
        .set_file_name("transcript.txt")
        .save_file()
        .await;

    match handle {
        None => Ok(None),
        Some(fh) => {
            std::fs::write(fh.path(), text.as_bytes()).map_err(|e| e.to_string())?;
            if let Err(e) = Sidecar::write_threads_to(&sidecar_threads, fh.path()) {
                log::error!("sidecar write on manual export failed: {e}");
            }
            Ok(Some(fh.path().to_string_lossy().to_string()))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteArg {
    pub insert_after_index: i64,
    pub text: String,
}

#[tauri::command]
pub async fn export_transcript_with_notes(
    state: State<'_, Arc<Mutex<AppState>>>,
    notes: Vec<NoteArg>,
) -> Result<Option<String>, String> {
    let (entries, sidecar_threads) = {
        let s = state.lock().unwrap();
        let threads = s.sidecar.as_ref().map(|sc| sc.threads().to_vec()).unwrap_or_default();
        (s.entries.clone(), threads)
    };

    let mut lines: Vec<String> = Vec::new();

    for note in notes.iter().filter(|n| n.insert_after_index < 0) {
        if !note.text.is_empty() {
            lines.push(format!("[note] {}\n", note.text));
        }
    }

    for (idx, entry) in entries.iter().enumerate() {
        lines.push(transcript::format_line(entry));
        for note in notes.iter().filter(|n| n.insert_after_index == idx as i64) {
            if !note.text.is_empty() {
                lines.push(format!("[note] {}\n", note.text));
            }
        }
    }

    let text: String = lines.concat();

    if text.is_empty() {
        return Ok(None);
    }

    let handle = rfd::AsyncFileDialog::new()
        .add_filter("Text", &["txt"])
        .set_file_name("transcript.txt")
        .save_file()
        .await;

    match handle {
        None => Ok(None),
        Some(fh) => {
            std::fs::write(fh.path(), text.as_bytes()).map_err(|e| e.to_string())?;
            if let Err(e) = Sidecar::write_threads_to(&sidecar_threads, fh.path()) {
                log::error!("sidecar write on manual export failed: {e}");
            }
            Ok(Some(fh.path().to_string_lossy().to_string()))
        }
    }
}

#[tauri::command]
pub fn reset_transcript(state: State<'_, Arc<Mutex<AppState>>>) {
    let mut s = state.lock().unwrap();
    s.entries.clear();
    s.sidecar = None;
}

#[tauri::command]
pub fn edit_entry(
    state: State<'_, Arc<Mutex<AppState>>>,
    utterance_id: String,
    text: String,
) -> Result<(), String> {
    let id = utterance_id
        .parse::<uuid::Uuid>()
        .map_err(|e| e.to_string())?;
    let mut s = state.lock().unwrap();
    if let Some(entry) = s.entries.iter_mut().find(|e| e.utterance_id == id) {
        entry.text = text;
        Ok(())
    } else {
        Err(format!("Entry not found: {utterance_id}"))
    }
}

#[derive(Serialize)]
pub struct PermissionStatus {
    pub microphone: bool,
    pub screen_recording: bool,
}

#[tauri::command]
pub fn check_permissions() -> PermissionStatus {
    #[cfg(target_os = "macos")]
    {
        use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGPreflightScreenCaptureAccess() -> bool;
        }

        let mic_granted = unsafe {
            // AVMediaTypeAudio is a static Option<&AVMediaType>; it is always Some on macOS.
            let media_type = AVMediaTypeAudio.expect("AVMediaTypeAudio is always present");
            AVCaptureDevice::authorizationStatusForMediaType(media_type)
                == AVAuthorizationStatus::Authorized
        };
        let screen_granted = unsafe { CGPreflightScreenCaptureAccess() };

        PermissionStatus { microphone: mic_granted, screen_recording: screen_granted }
    }
    #[cfg(not(target_os = "macos"))]
    {
        PermissionStatus { microphone: false, screen_recording: false }
    }
}

#[tauri::command]
pub fn open_system_settings(section: &str) {
    let url = match section {
        "microphone" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        "screen-recording" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        _ => "x-apple.systempreferences:",
    };
    let _ = std::process::Command::new("open").arg(url).spawn();
}

// ─── plugin commands ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn get_plugins(state: State<'_, Arc<Mutex<AppState>>>) -> Vec<PluginConfig> {
    let fresh = buddy::plugins::load_plugins();
    let mut s = state.lock().unwrap();
    s.plugins = fresh.clone();
    let disabled = s.settings.disabled_plugins.clone();
    fresh.into_iter().filter(|p| !disabled.contains(&p.id)).collect()
}

#[tauri::command]
pub fn get_all_plugins(state: State<'_, Arc<Mutex<AppState>>>) -> Vec<PluginConfig> {
    let fresh = buddy::plugins::load_plugins();
    state.lock().unwrap().plugins = fresh.clone();
    fresh
}

#[tauri::command]
pub async fn invoke_plugin(
    state: State<'_, Arc<Mutex<AppState>>>,
    plugin_id: String,
    selection: LineSelection,
    custom_prompt: Option<String>,
) -> Result<LLMThread, String> {
    let state_arc = Arc::clone(&*state);
    drop(state);

    let (prompt, model, provider_name, plugin_name) = {
        let s = state_arc.lock().unwrap();
        if s.shutting_down.load(Ordering::SeqCst) {
            return Err("App is shutting down".to_string());
        }

        if plugin_id == "custom" {
            let custom = custom_prompt.ok_or("custom_prompt is required for plugin_id=\"custom\"")?;
            let default_id = s.settings.default_plugin_id.as_deref();
            let plugin = default_id
                .and_then(|id| s.plugins.iter().find(|p| p.id == id))
                .or_else(|| s.plugins.first());
            let (provider_name, model) = plugin
                .map(|p| (p.provider.clone(), p.model.clone()))
                .unwrap_or_else(|| ("anthropic".to_string(), "claude-sonnet-4-6".to_string()));
            (custom, model, provider_name, "Custom".to_string())
        } else {
            let plugin = s
                .plugins
                .iter()
                .find(|p| p.id == plugin_id)
                .ok_or_else(|| format!("Plugin not found: {plugin_id}"))?
                .clone();

            let selection_text = if let Some(ref override_text) = selection.override_text {
                override_text.clone()
            } else if s.entries.is_empty() {
                String::new()
            } else {
                let start = selection.start.min(s.entries.len() - 1);
                let end = selection.end.min(s.entries.len() - 1);
                s.entries[start..=end].iter().map(transcript::format_line).collect()
            };

            let prompt = plugin.template.replace("{{selection}}", &selection_text);
            (prompt, plugin.model.clone(), plugin.provider.clone(), plugin.name.clone())
        }
    };

    let prompt_clone = prompt.clone();
    let model_clone = model.clone();
    let provider_clone = provider_name.clone();

    let response = tokio::task::spawn_blocking(move || {
        ProviderFactory::get(&provider_clone)
            .map_err(|e| e.to_string())?
            .complete(&prompt_clone, &model_clone)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
    .map_err(|e| {
        log::error!("invoke_plugin LLM call failed: {e}");
        e
    })?;

    let thread = LLMThread {
        id: uuid::Uuid::new_v4().to_string(),
        plugin_id,
        plugin_name,
        anchor: selection.end,
        selection,
        prompt,
        response,
        provider: provider_name,
        model,
        timestamp_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    };

    {
        let mut s = state_arc.lock().unwrap();
        if let Some(ref mut sidecar) = s.sidecar {
            if let Err(e) = sidecar.append(thread.clone()) {
                log::error!("Failed to append thread to sidecar: {e}");
            }
        }
    }

    Ok(thread)
}

#[tauri::command]
pub async fn rerun_plugin(
    state: State<'_, Arc<Mutex<AppState>>>,
    thread_id: String,
) -> Result<LLMThread, String> {
    let state_arc = Arc::clone(&*state);
    drop(state);

    let (prompt, model, provider_name, mut thread) = {
        let s = state_arc.lock().unwrap();
        if s.shutting_down.load(Ordering::SeqCst) {
            return Err("App is shutting down".to_string());
        }
        let thread = s
            .sidecar
            .as_ref()
            .and_then(|sc| sc.threads().iter().find(|t| t.id == thread_id).cloned())
            .ok_or_else(|| format!("Thread not found: {thread_id}"))?;

        let plugin = s.plugins.iter().find(|p| p.id == thread.plugin_id).cloned();
        let provider_name = plugin
            .map(|p| p.provider)
            .unwrap_or_else(|| "anthropic".to_string());

        (thread.prompt.clone(), thread.model.clone(), provider_name, thread)
    };

    let prompt_clone = prompt.clone();
    let model_clone = model.clone();
    let provider_clone = provider_name.clone();

    let response = tokio::task::spawn_blocking(move || {
        ProviderFactory::get(&provider_clone)
            .map_err(|e| e.to_string())?
            .complete(&prompt_clone, &model_clone)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
    .map_err(|e| {
        log::error!("rerun_plugin LLM call failed: {e}");
        e
    })?;

    thread.response = response;
    thread.provider = provider_name;
    thread.timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    {
        let mut s = state_arc.lock().unwrap();
        if let Some(ref mut sidecar) = s.sidecar {
            if let Err(e) = sidecar.replace(thread.clone()) {
                log::error!("Failed to replace thread in sidecar: {e}");
            }
        }
    }

    Ok(thread)
}

#[tauri::command]
pub fn get_sidecar_threads(state: State<'_, Arc<Mutex<AppState>>>) -> Vec<LLMThread> {
    state
        .lock()
        .unwrap()
        .sidecar
        .as_ref()
        .map(|sc| sc.threads().to_vec())
        .unwrap_or_default()
}
