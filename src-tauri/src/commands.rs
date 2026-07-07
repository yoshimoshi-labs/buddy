use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use buddy::{
    engine::whisper::StubEngine,
    models::{self, DownloadEvent, ModelId, ModelSource, ModelSpec},
    plugins::{PluginConfig, ProviderFactory},
    session::{
        self, apply, Anchor, Format, LLMThread, Mutation, Selection, SessionEvent,
        SessionSnapshotDto, Turn,
    },
    settings::{self, CustomWhisperConfig, RunningApp, Settings},
    transcript::TranscriptEntry,
};

use crate::state::{spawn_engine_load, AppState, ModelUiState};

// ─── session event plumbing ───────────────────────────────────────────────────

/// Apply a mutation to the owned session and broadcast the resulting
/// `session-event`. The single write path: pipeline output, user edits, and
/// note/thread commands all funnel through here.
pub fn apply_and_emit(state: &Arc<Mutex<AppState>>, app: &AppHandle, mutation: Mutation) {
    let event = {
        let mut s = state.lock().unwrap();
        apply(&mut s.session, mutation)
    };
    if let Some(event) = event {
        app.emit("session-event", &event).ok();
    }
}

// ─── payload types ───────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
pub struct ModelProgressPayload {
    pub model_id: ModelId,
    pub files_done: usize,
    pub total: usize,
    pub current_file: String,
}

#[derive(Serialize, Clone)]
pub struct ModelReadyPayload {
    pub model_id: ModelId,
}

#[derive(Serialize, Clone)]
pub struct ModelErrorPayload {
    pub model_id: ModelId,
    pub message: String,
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

// ─── session ───────────────────────────────────────────────────────────────

#[tauri::command]
pub fn get_session(state: State<'_, Arc<Mutex<AppState>>>) -> SessionSnapshotDto {
    SessionSnapshotDto::from(&state.lock().unwrap().session)
}

// ─── settings ────────────────────────────────────────────────────────────────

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

// ─── recording ───────────────────────────────────────────────────────────────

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
        s.is_recording = true;
        s.is_paused = false;
    }
    apply_and_emit(&state, &app_handle, Mutation::SetStatus(session::SessionStatus::Recording));

    // Transcript listener — runs until pipeline stops and transcript_rx closes
    let state_t = Arc::clone(&*state);
    let app_t = app_handle.clone();
    std::thread::Builder::new()
        .name("transcript-listener".into())
        .spawn(move || {
            for entry in transcript_rx {
                apply_and_emit(&state_t, &app_t, Mutation::UpsertEntry(entry));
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
                state_s.lock().unwrap().system_status = status;
                app_s
                    .emit(
                        "session-event",
                        &SessionEvent::AudioStatus { status: status_str.to_string() },
                    )
                    .ok();
            }
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub fn pause_recording(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<(), String> {
    {
        let s = state.lock().unwrap();
        if !s.is_recording || s.is_paused {
            return Ok(());
        }
        if let Some(p) = &s.pipeline {
            p.pause();
        }
    }
    state.lock().unwrap().is_paused = true;
    apply_and_emit(&state, &app_handle, Mutation::SetStatus(session::SessionStatus::Paused));
    Ok(())
}

#[tauri::command]
pub fn resume_recording(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<(), String> {
    {
        let s = state.lock().unwrap();
        if !s.is_recording || !s.is_paused {
            return Ok(());
        }
        if let Some(p) = &s.pipeline {
            p.resume();
        }
    }
    state.lock().unwrap().is_paused = false;
    apply_and_emit(&state, &app_handle, Mutation::SetStatus(session::SessionStatus::Recording));
    Ok(())
}

#[tauri::command]
pub fn stop_recording(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<Option<String>, String> {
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

    apply_and_emit(&state, &app_handle, Mutation::SetStatus(session::SessionStatus::Idle));

    let mut s = state.lock().unwrap();
    s.system_status = buddy::audio::supervisor::SystemAudioStatus::Disabled;

    // Auto-export if the setting is enabled
    if s.settings.auto_export {
        let text = session::render(&s.session, Format::Txt);
        if !text.is_empty() {
            match buddy::transcript::write_to_default_location(&text) {
                Ok(path) => return Ok(Some(path.to_string_lossy().to_string())),
                Err(e) => {
                    log::error!("auto-export failed: {e}");
                    return Err(format!("Auto-export failed: {e}"));
                }
            }
        }
    }

    Ok(None)
}

// ─── models ──────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn get_model_states(state: State<'_, Arc<Mutex<AppState>>>) -> Vec<ModelStateEntry> {
    let s = state.lock().unwrap();
    models::registry(&s.settings)
        .into_iter()
        .map(|spec| {
            let model_state = s
                .model_states
                .get(&spec.id)
                .cloned()
                .unwrap_or(ModelUiState::NeedsDownload);
            ModelStateEntry {
                id: spec.id,
                display: spec.display,
                params: spec.params,
                size_hint: spec.size_hint,
                source: spec.source,
                state: model_state,
            }
        })
        .collect()
}

fn spawn_download_job(
    app_handle: AppHandle,
    state_arc: Arc<Mutex<AppState>>,
    spec: ModelSpec,
) -> Result<(), String> {
    let model_id = spec.id.clone();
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
                        let payload = ModelProgressPayload {
                            model_id: model_id.clone(),
                            files_done: index,
                            total,
                            current_file: filename.clone(),
                        };
                        app_handle.emit("model-progress", &payload).ok();
                        state_arc.lock().unwrap().model_states.insert(
                            model_id.clone(),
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
                            s.model_states.get(&model_id)
                        {
                            let total = *total;
                            let current = current.clone();
                            let payload = ModelProgressPayload {
                                model_id: model_id.clone(),
                                files_done: index + 1,
                                total,
                                current_file: current.clone(),
                            };
                            app_handle.emit("model-progress", &payload).ok();
                            s.model_states.insert(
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
                        state_arc
                            .lock()
                            .unwrap()
                            .model_states
                            .insert(model_id.clone(), ModelUiState::Ready);
                        app_handle
                            .emit("model-ready", ModelReadyPayload { model_id: model_id.clone() })
                            .ok();

                        let (confirmed_id, preview_slot, confirmed_slot) = {
                            let s = state_arc.lock().unwrap();
                            (
                                s.settings.confirmed_model.clone(),
                                Arc::clone(&s.preview_engine),
                                Arc::clone(&s.confirmed_engine),
                            )
                        };

                        if model_id.as_str() == models::MOONSHINE_TINY_ID {
                            spawn_engine_load("preview-loader", spec.clone(), preview_slot);
                        }
                        if model_id == confirmed_id {
                            spawn_engine_load("confirmed-loader", spec.clone(), confirmed_slot);
                        }
                    }
                    DownloadEvent::Error(msg) => {
                        log::error!("Download error for {model_id}: {msg}");
                        state_arc.lock().unwrap().model_states.insert(
                            model_id.clone(),
                            ModelUiState::Error { message: msg.clone() },
                        );
                        app_handle
                            .emit(
                                "model-error",
                                ModelErrorPayload { model_id: model_id.clone(), message: msg },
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
    model_id: ModelId,
) -> Result<(), String> {
    let spec = {
        let mut s = state.lock().unwrap();
        let spec = models::spec_for(&s.settings, &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;

        if matches!(s.model_states.get(&model_id), Some(ModelUiState::Downloading { .. })) {
            return Ok(());
        }
        s.model_states.insert(
            model_id.clone(),
            ModelUiState::Downloading {
                files_done: 0,
                total: spec.files.len(),
                current: String::new(),
            },
        );
        spec
    };

    spawn_download_job(app_handle, Arc::clone(&*state), spec)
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
    let spec = models::spec_for_custom(&cfg);

    {
        let mut s = state.lock().unwrap();
        // Replace an existing entry for the same repo+file (label/meta edits),
        // otherwise append.
        match s
            .settings
            .custom_models
            .iter_mut()
            .find(|c| models::custom_model_id(c) == spec.id)
        {
            Some(existing) => *existing = cfg,
            None => s.settings.custom_models.push(cfg),
        }
        settings::save(&s.settings).map_err(|e| e.to_string())?;
        s.model_states.insert(
            spec.id.clone(),
            ModelUiState::Downloading {
                files_done: 0,
                total: spec.files.len(),
                current: String::new(),
            },
        );
    }

    spawn_download_job(app_handle, Arc::clone(&*state), spec)
}

#[tauri::command]
pub fn delete_model(
    state: State<'_, Arc<Mutex<AppState>>>,
    model_id: ModelId,
) -> Result<(), String> {
    let mut s = state.lock().unwrap();
    let spec = models::spec_for(&s.settings, &model_id)
        .ok_or_else(|| format!("Unknown model: {model_id}"))?;
    models::delete(&spec).map_err(|e| e.to_string())?;

    s.model_states.insert(model_id.clone(), ModelUiState::NeedsDownload);

    if model_id == s.settings.confirmed_model {
        *s.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
    }
    if model_id.as_str() == models::MOONSHINE_TINY_ID {
        *s.preview_engine.lock().unwrap() = Box::new(StubEngine);
    }

    Ok(())
}

#[tauri::command]
pub fn remove_custom_whisper(
    state: State<'_, Arc<Mutex<AppState>>>,
    model_id: ModelId,
) -> Result<(), String> {
    let mut s = state.lock().unwrap();
    let spec = models::spec_for(&s.settings, &model_id)
        .ok_or_else(|| format!("Unknown model: {model_id}"))?;
    if spec.source != ModelSource::Custom {
        return Err(format!("Not a custom model: {model_id}"));
    }
    models::delete(&spec).map_err(|e| e.to_string())?;

    s.settings
        .custom_models
        .retain(|c| models::custom_model_id(c) != model_id);
    s.model_states.remove(&model_id);

    if s.settings.confirmed_model == model_id {
        s.settings.confirmed_model = ModelId::from(models::DEFAULT_MODEL_ID);
        *s.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
    }
    settings::save(&s.settings).map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub fn swap_engine(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    model_id: ModelId,
) -> Result<(), String> {
    let (spec, confirmed_slot) = {
        let mut s = state.lock().unwrap();
        let spec = models::spec_for(&s.settings, &model_id)
            .ok_or_else(|| format!("Unknown model: {model_id}"))?;
        s.settings.confirmed_model = model_id.clone();
        if let Err(e) = settings::save(&s.settings) {
            log::error!("Failed to save settings after engine swap: {e}");
        }
        (spec, Arc::clone(&s.confirmed_engine))
    };

    std::thread::Builder::new()
        .name("engine-swap".into())
        .spawn(move || {
            match buddy::engine::load(&spec) {
                Ok(new_engine) => {
                    *confirmed_slot.lock().unwrap() = new_engine;
                    log::info!("Confirmed engine swapped to {}", spec.id);
                }
                Err(e) => log::error!("Engine swap failed: {e}"),
            }
            app_handle.emit("engine-swap-done", ()).ok();
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

// ─── export & transcript ─────────────────────────────────────────────────────

#[tauri::command]
pub async fn export_transcript(
    state: State<'_, Arc<Mutex<AppState>>>,
) -> Result<Option<String>, String> {
    let text = {
        let s = state.lock().unwrap();
        session::render(&s.session, Format::Txt)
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
            Ok(Some(fh.path().to_string_lossy().to_string()))
        }
    }
}

#[tauri::command]
pub fn reset_transcript(app_handle: AppHandle, state: State<'_, Arc<Mutex<AppState>>>) {
    apply_and_emit(&state, &app_handle, Mutation::Reset);
}

#[tauri::command]
pub fn edit_entry(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    utterance_id: String,
    text: String,
) -> Result<(), String> {
    let id = utterance_id
        .parse::<uuid::Uuid>()
        .map_err(|e| e.to_string())?;
    apply_and_emit(&state, &app_handle, Mutation::EditEntry { id, text });
    Ok(())
}

// ─── notes ───────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn add_note(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    anchor: Option<String>,
    text: Option<String>,
) -> String {
    let id = uuid::Uuid::new_v4();
    let note = session::Note {
        id,
        text: text.unwrap_or_default(),
        anchor: Anchor::from_wire(anchor.as_deref()),
    };
    apply_and_emit(&state, &app_handle, Mutation::AddNote(note));
    id.to_string()
}

#[tauri::command]
pub fn update_note(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    id: String,
    text: String,
) -> Result<(), String> {
    let id = id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;
    apply_and_emit(&state, &app_handle, Mutation::UpdateNote { id, text });
    Ok(())
}

#[tauri::command]
pub fn delete_note(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    id: String,
) -> Result<(), String> {
    let id = id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;
    apply_and_emit(&state, &app_handle, Mutation::DeleteNote { id });
    Ok(())
}

#[tauri::command]
pub fn move_note(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    id: String,
    anchor: Option<String>,
) -> Result<(), String> {
    let id = id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;
    apply_and_emit(
        &state,
        &app_handle,
        Mutation::MoveNote { id, anchor: Anchor::from_wire(anchor.as_deref()) },
    );
    Ok(())
}

// ─── permissions & system ────────────────────────────────────────────────────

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

/// Resolved selection snapshot sent from the frontend at invocation time.
#[derive(Deserialize)]
pub struct SelectionArg {
    #[serde(default)]
    pub entry_ids: Vec<String>,
    pub text: String,
}

fn parse_entry_ids(ids: &[String]) -> Vec<uuid::Uuid> {
    ids.iter().filter_map(|s| s.parse::<uuid::Uuid>().ok()).collect()
}

/// Run one non-streaming completion on a blocking worker.
async fn run_completion(prompt: String, model: String, provider: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        ProviderFactory::get(&provider)
            .map_err(|e| e.to_string())?
            .complete(&prompt, &model)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
}

#[tauri::command]
pub async fn invoke_plugin(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    plugin_id: String,
    selection: SelectionArg,
    anchor: Option<String>,
    custom_prompt: Option<String>,
) -> Result<(), String> {
    let state_arc = Arc::clone(&*state);
    drop(state);

    let (prompt, model, provider_name, plugin_name) = {
        let s = state_arc.lock().unwrap();
        if s.shutting_down.load(Ordering::SeqCst) {
            return Err("App is shutting down".to_string());
        }

        if plugin_id == "custom" {
            let custom =
                custom_prompt.ok_or("custom_prompt is required for plugin_id=\"custom\"")?;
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
            let prompt = buddy::plugins::expand_template(&plugin.template, &selection.text);
            (prompt, plugin.model.clone(), plugin.provider.clone(), plugin.name.clone())
        }
    };

    let response = run_completion(prompt.clone(), model.clone(), provider_name.clone())
        .await
        .map_err(|e| {
            log::error!("invoke_plugin LLM call failed: {e}");
            e
        })?;

    let thread = LLMThread {
        id: uuid::Uuid::new_v4(),
        plugin_id,
        plugin_name,
        anchor: Anchor::from_wire(anchor.as_deref()),
        selection: Selection {
            entry_ids: parse_entry_ids(&selection.entry_ids),
            text: selection.text,
        },
        turns: vec![Turn::user(prompt), Turn::assistant(response)],
        provider: provider_name,
        model,
    };

    apply_and_emit(&state_arc, &app_handle, Mutation::AddThread(thread));
    Ok(())
}

#[tauri::command]
pub async fn rerun_plugin(
    app_handle: AppHandle,
    state: State<'_, Arc<Mutex<AppState>>>,
    thread_id: String,
) -> Result<(), String> {
    let state_arc = Arc::clone(&*state);
    drop(state);

    let tid = thread_id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;

    let (prompt, model, provider_name) = {
        let s = state_arc.lock().unwrap();
        if s.shutting_down.load(Ordering::SeqCst) {
            return Err("App is shutting down".to_string());
        }
        let thread = s
            .session
            .threads
            .iter()
            .find(|t| t.id == tid)
            .ok_or_else(|| format!("Thread not found: {thread_id}"))?;

        // Provider follows the plugin config if it still exists, else the
        // thread's recorded provider.
        let provider_name = s
            .plugins
            .iter()
            .find(|p| p.id == thread.plugin_id)
            .map(|p| p.provider.clone())
            .unwrap_or_else(|| thread.provider.clone());

        (thread.prompt().to_string(), thread.model.clone(), provider_name)
    };

    let response = run_completion(prompt.clone(), model.clone(), provider_name.clone())
        .await
        .map_err(|e| {
            log::error!("rerun_plugin LLM call failed: {e}");
            e
        })?;

    apply_and_emit(
        &state_arc,
        &app_handle,
        Mutation::AppendTurns {
            thread_id: tid,
            turns: vec![Turn::user(prompt), Turn::assistant(response)],
        },
    );
    Ok(())
}
