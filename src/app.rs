use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

use chrono::{DateTime, Local};

use crate::audio::pipeline::AudioPipeline;
use crate::audio::supervisor::SystemAudioStatus;
use crate::engine::{
    moonshine::{resolve_moonshine_models, MoonshineEngine},
    whisper::{resolve_whisper_model, StubEngine, WhisperEngine},
    TranscriptionEngine,
};
use crate::models::{self, DownloadEvent, ModelStatus};
use crate::settings::{self, EngineChoice, RunningApp, Settings};
use crate::transcript::{
    format_line, upsert_entry, EntryState, SessionFile, Speaker, TranscriptEntry,
};

// ─── per-model UI state ───────────────────────────────────────────────────────

#[derive(Clone)]
enum ModelUiState {
    Ready,
    NeedsDownload,
    Downloading {
        files_done: usize,
        total: usize,
        current: String,
    },
    Error(String),
}

impl ModelUiState {
    fn is_ready(&self) -> bool {
        matches!(self, ModelUiState::Ready)
    }
}

// ─── app ─────────────────────────────────────────────────────────────────────

pub struct BuddyApp {
    pipeline: Option<AudioPipeline>,
    transcript_rx: mpsc::Receiver<TranscriptEntry>,
    transcript_tx: mpsc::Sender<TranscriptEntry>,
    entries: Vec<TranscriptEntry>,
    is_recording: bool,
    preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    egui_ctx: egui::Context,
    auto_scroll: bool,
    session_file: Option<SessionFile>,
    // Settings
    current_settings: Settings,
    show_settings: bool,
    // Running apps list for the settings pane.
    running_apps: Vec<RunningApp>,
    // Engine hot-swap state.
    is_switching_engine: bool,
    swap_done_rx: Option<mpsc::Receiver<()>>,
    // System audio supervisor status.
    system_status: SystemAudioStatus,
    status_rx: Option<mpsc::Receiver<SystemAudioStatus>>,
    // Model download tracking (Task 4.1).
    model_event_tx: mpsc::Sender<(EngineChoice, DownloadEvent)>,
    model_event_rx: mpsc::Receiver<(EngineChoice, DownloadEvent)>,
    model_states: HashMap<EngineChoice, ModelUiState>,
}

impl BuddyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::from_ctx(cc.egui_ctx.clone())
    }

    pub fn from_ctx(egui_ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<TranscriptEntry>();
        let (model_tx, model_rx) = mpsc::channel::<(EngineChoice, DownloadEvent)>();

        let preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));
        let confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));

        // Determine initial model states without downloading.
        let all_choices = [
            EngineChoice::WhisperTiny,
            EngineChoice::WhisperBase,
            EngineChoice::WhisperLargeV3Turbo,
            EngineChoice::MoonshineTiny,
        ];
        let model_states: HashMap<EngineChoice, ModelUiState> = all_choices
            .iter()
            .map(|c| {
                let state = match models::check_status(c) {
                    ModelStatus::Ready => ModelUiState::Ready,
                    ModelStatus::NeedsDownload => ModelUiState::NeedsDownload,
                };
                (c.clone(), state)
            })
            .collect();

        // Load preview engine (Moonshine Tiny) only if already cached.
        if model_states
            .get(&EngineChoice::MoonshineTiny)
            .map(|s| s.is_ready())
            .unwrap_or(false)
        {
            let preview_slot = Arc::clone(&preview_engine);
            std::thread::Builder::new()
                .name("moonshine-loader".into())
                .spawn(move || match resolve_moonshine_models("tiny") {
                    Ok(models) => match MoonshineEngine::load(&models, "moonshine-tiny") {
                        Ok(engine) => {
                            *preview_slot.lock().unwrap() = Box::new(engine);
                            log::info!("Moonshine tiny model loaded");
                        }
                        Err(e) => log::error!("Failed to load Moonshine model: {e}"),
                    },
                    Err(e) => log::error!("Failed to resolve Moonshine models: {e}"),
                })
                .expect("failed to spawn moonshine-loader thread");
        }

        let current_settings = settings::load();
        let initial_engine_choice = current_settings.confirmed_engine.clone();

        // Load confirmed engine only if already cached.
        if model_states
            .get(&initial_engine_choice)
            .map(|s| s.is_ready())
            .unwrap_or(false)
        {
            let confirmed_slot = Arc::clone(&confirmed_engine);
            std::thread::Builder::new()
                .name("whisper-loader".into())
                .spawn(move || match load_engine_for_choice(&initial_engine_choice) {
                    Ok(engine) => {
                        *confirmed_slot.lock().unwrap() = engine;
                        log::info!("Confirmed engine loaded: {initial_engine_choice}");
                    }
                    Err(e) => log::error!("Failed to load confirmed engine: {e}"),
                })
                .expect("failed to spawn whisper-loader thread");
        }

        // Mark Moonshine as downloading if we should kick off an auto-download on first launch.
        // (We don't auto-download; user must initiate from Settings.)

        Self {
            pipeline: None,
            transcript_rx: rx,
            transcript_tx: tx,
            entries: Vec::new(),
            is_recording: false,
            preview_engine,
            confirmed_engine,
            egui_ctx,
            auto_scroll: true,
            session_file: None,
            current_settings,
            show_settings: false,
            running_apps: Vec::new(),
            is_switching_engine: false,
            swap_done_rx: None,
            system_status: SystemAudioStatus::Disabled,
            status_rx: None,
            model_event_tx: model_tx,
            model_event_rx: model_rx,
            model_states,
        }
    }

    fn refresh_running_apps(&mut self) {
        self.running_apps = settings::list_running_apps();
    }

    fn start_engine_swap(&mut self, choice: EngineChoice) {
        if self.is_switching_engine {
            return;
        }
        self.is_switching_engine = true;
        self.current_settings.confirmed_engine = choice.clone();
        if let Err(e) = settings::save(&self.current_settings) {
            log::error!("Failed to save settings after engine change: {e}");
        }

        let (done_tx, done_rx) = mpsc::channel();
        self.swap_done_rx = Some(done_rx);

        let slot = Arc::clone(&self.confirmed_engine);
        let ctx = self.egui_ctx.clone();
        std::thread::Builder::new()
            .name("engine-swap".into())
            .spawn(move || {
                match load_engine_for_choice(&choice) {
                    Ok(new_engine) => {
                        *slot.lock().unwrap() = new_engine;
                        log::info!("Confirmed engine swapped to {choice}");
                    }
                    Err(e) => log::error!("Engine swap failed: {e}"),
                }
                let _ = done_tx.send(());
                ctx.request_repaint();
            })
            .expect("failed to spawn engine-swap thread");
    }

    /// Starts a background download for `choice` and streams progress events into `model_states`.
    fn start_download(&mut self, choice: EngineChoice) {
        if matches!(
            self.model_states.get(&choice),
            Some(ModelUiState::Downloading { .. })
        ) {
            return; // already in progress
        }

        self.model_states.insert(
            choice.clone(),
            ModelUiState::Downloading {
                files_done: 0,
                total: models::model_spec(&choice).files.len(),
                current: String::new(),
            },
        );

        // Forward inner DownloadEvents to the tagged (EngineChoice, DownloadEvent) channel.
        let (inner_tx, inner_rx) = mpsc::channel::<DownloadEvent>();
        let outer_tx = self.model_event_tx.clone();
        let ctx = self.egui_ctx.clone();
        let forward_choice = choice.clone();
        std::thread::spawn(move || {
            for ev in inner_rx {
                let _ = outer_tx.send((forward_choice.clone(), ev));
                ctx.request_repaint();
            }
        });

        std::thread::Builder::new()
            .name(format!("download-{choice}"))
            .spawn(move || {
                if let Err(e) = models::download(&choice, &inner_tx) {
                    let _ = inner_tx.send(DownloadEvent::Error(e.to_string()));
                }
            })
            .expect("failed to spawn download thread");
    }

    /// Called when a download completes successfully for `choice`.
    /// Loads the freshly-downloaded engine into the appropriate slot.
    fn on_download_complete(&mut self, choice: EngineChoice) {
        self.model_states.insert(choice.clone(), ModelUiState::Ready);

        let preview_choice = EngineChoice::MoonshineTiny;
        if choice == preview_choice {
            let slot = Arc::clone(&self.preview_engine);
            std::thread::Builder::new()
                .name("moonshine-loader".into())
                .spawn(move || match resolve_moonshine_models("tiny") {
                    Ok(m) => match MoonshineEngine::load(&m, "moonshine-tiny") {
                        Ok(e) => {
                            *slot.lock().unwrap() = Box::new(e);
                            log::info!("Moonshine tiny loaded after download");
                        }
                        Err(e) => log::error!("Moonshine load failed: {e}"),
                    },
                    Err(e) => log::error!("Moonshine resolve failed: {e}"),
                })
                .ok();
        }

        if choice == self.current_settings.confirmed_engine {
            let slot = Arc::clone(&self.confirmed_engine);
            let choice2 = choice.clone();
            std::thread::Builder::new()
                .name("confirmed-loader".into())
                .spawn(move || match load_engine_for_choice(&choice2) {
                    Ok(e) => {
                        *slot.lock().unwrap() = e;
                        log::info!("Confirmed engine loaded after download: {choice2}");
                    }
                    Err(e) => log::error!("Confirmed engine load failed: {e}"),
                })
                .ok();
        }
    }

    fn confirmed_model_ready(&self) -> bool {
        self.model_states
            .get(&self.current_settings.confirmed_engine)
            .map(|s| s.is_ready())
            .unwrap_or(false)
    }
}

fn load_engine_for_choice(
    choice: &EngineChoice,
) -> anyhow::Result<Box<dyn TranscriptionEngine>> {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioSource, ChunkPass, UtteranceChunk};
    use crate::transcript::{EntryState, Speaker, TranscriptEntry};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    struct TrackingEngine {
        id: &'static str,
    }

    impl TranscriptionEngine for TrackingEngine {
        fn transcribe(&mut self, _: &[f32], _: u32) -> anyhow::Result<String> {
            Ok(self.id.to_string())
        }
        fn name(&self) -> &str {
            self.id
        }
        fn model_label(&self) -> &str {
            self.id
        }
    }

    fn make_confirmed_chunk() -> UtteranceChunk {
        UtteranceChunk {
            utterance_id: Uuid::new_v4(),
            source: AudioSource::Mic,
            samples: vec![0.0; 64],
            pass: ChunkPass::Confirmed,
        }
    }

    #[test]
    fn chunks_after_swap_use_new_engine_zero_lost() {
        let slot: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(TrackingEngine { id: "old" })));

        let (chunk_tx, chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (entry_tx, entry_rx) = mpsc::channel::<TranscriptEntry>();

        // Mirror the confirmed worker from pipeline.rs.
        let slot_worker = Arc::clone(&slot);
        std::thread::spawn(move || {
            for chunk in chunk_rx {
                let text = slot_worker
                    .lock()
                    .unwrap()
                    .transcribe(&chunk.samples, 16_000)
                    .unwrap();
                let _ = entry_tx.send(TranscriptEntry {
                    utterance_id: chunk.utterance_id,
                    speaker: Speaker::You,
                    text,
                    state: EntryState::Confirmed,
                    timestamp: std::time::SystemTime::now(),
                });
            }
        });

        // First chunk uses old engine.
        chunk_tx.send(make_confirmed_chunk()).unwrap();
        let e1 = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(e1.text, "old");

        // Swap engine on background thread (simulates slow load).
        let slot_swap = Arc::clone(&slot);
        let (swap_done_tx, swap_done_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            *slot_swap.lock().unwrap() = Box::new(TrackingEngine { id: "new" });
            let _ = swap_done_tx.send(());
        });
        swap_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();

        // Chunks after swap use new engine; none lost.
        chunk_tx.send(make_confirmed_chunk()).unwrap();
        chunk_tx.send(make_confirmed_chunk()).unwrap();
        let e2 = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let e3 = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(e2.text, "new");
        assert_eq!(e3.text, "new");
    }

    #[test]
    fn in_flight_chunk_completes_on_old_engine_before_swap() {
        use std::sync::Barrier;

        let barrier = Arc::new(Barrier::new(2));
        let barrier_engine = Arc::clone(&barrier);

        struct BlockingEngine {
            id: &'static str,
            barrier: Arc<Barrier>,
        }
        impl TranscriptionEngine for BlockingEngine {
            fn transcribe(&mut self, _: &[f32], _: u32) -> anyhow::Result<String> {
                self.barrier.wait(); // signal that transcribe has started
                self.barrier.wait(); // wait for test to attempt swap
                Ok(self.id.to_string())
            }
            fn name(&self) -> &str {
                self.id
            }
            fn model_label(&self) -> &str {
                self.id
            }
        }

        let slot: Arc<Mutex<Box<dyn TranscriptionEngine>>> = Arc::new(Mutex::new(Box::new(
            BlockingEngine {
                id: "old",
                barrier: barrier_engine,
            },
        )));

        let (chunk_tx, chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (entry_tx, entry_rx) = mpsc::channel::<TranscriptEntry>();

        let slot_worker = Arc::clone(&slot);
        std::thread::spawn(move || {
            for chunk in chunk_rx {
                let text = slot_worker
                    .lock()
                    .unwrap()
                    .transcribe(&chunk.samples, 16_000)
                    .unwrap();
                let _ = entry_tx.send(TranscriptEntry {
                    utterance_id: chunk.utterance_id,
                    speaker: Speaker::You,
                    text,
                    state: EntryState::Confirmed,
                    timestamp: std::time::SystemTime::now(),
                });
            }
        });

        // Start in-flight chunk.
        chunk_tx.send(make_confirmed_chunk()).unwrap();

        // Wait until transcribe() has started (holding the mutex).
        barrier.wait();

        // Attempt swap on background thread — it blocks until the mutex is released.
        let slot_swap = Arc::clone(&slot);
        let (swap_done_tx, swap_done_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            *slot_swap.lock().unwrap() = Box::new(TrackingEngine { id: "new" });
            let _ = swap_done_tx.send(());
        });

        // Unblock the in-flight transcribe.
        barrier.wait();

        // In-flight result must be from old engine.
        let e1 = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(e1.text, "old", "in-flight chunk must finish on old engine");

        // Wait for swap to complete.
        swap_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();

        // Next chunk uses new engine.
        chunk_tx.send(make_confirmed_chunk()).unwrap();
        let e2 = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(e2.text, "new");
    }
}

// ─── eframe::App ─────────────────────────────────────────────────────────────

impl eframe::App for BuddyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.swap_done_rx {
            if rx.try_recv().is_ok() {
                self.is_switching_engine = false;
                self.swap_done_rx = None;
                ctx.request_repaint();
            }
        }

        // Poll system audio status updates from the supervisor.
        if let Some(rx) = &self.status_rx {
            while let Ok(status) = rx.try_recv() {
                self.system_status = status;
                ctx.request_repaint();
            }
        }

        while let Ok(entry) = self.transcript_rx.try_recv() {
            if entry.state == EntryState::Confirmed {
                if let Some(sf) = &mut self.session_file {
                    if let Err(e) = sf.write_confirmed(&entry) {
                        log::error!("session file write failed: {e}");
                    }
                }
            }
            upsert_entry(&mut self.entries, entry);
        }

        // Process model download events.
        let mut completed: Vec<EngineChoice> = Vec::new();
        while let Ok((choice, event)) = self.model_event_rx.try_recv() {
            match event {
                DownloadEvent::FileStarted {
                    index,
                    total,
                    filename,
                } => {
                    self.model_states.insert(
                        choice,
                        ModelUiState::Downloading {
                            files_done: index,
                            total,
                            current: filename,
                        },
                    );
                }
                DownloadEvent::FileDone { index } => {
                    if let Some(ModelUiState::Downloading { total, current, .. }) =
                        self.model_states.get(&choice)
                    {
                        let total = *total;
                        let current = current.clone();
                        self.model_states.insert(
                            choice,
                            ModelUiState::Downloading {
                                files_done: index + 1,
                                total,
                                current,
                            },
                        );
                    }
                }
                DownloadEvent::Done => {
                    completed.push(choice);
                }
                DownloadEvent::Error(msg) => {
                    log::error!("Model download error: {msg}");
                    self.model_states
                        .insert(choice, ModelUiState::Error(msg));
                }
            }
            ctx.request_repaint();
        }
        for choice in completed {
            self.on_download_complete(choice);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Buddy");
                ui.separator();

                let model_ready = self.confirmed_model_ready();
                let label = if self.is_recording { "Stop" } else { "Start" };
                let start_btn = ui.add_enabled(model_ready || self.is_recording, egui::Button::new(label));
                if start_btn.clicked() {
                    if self.is_recording {
                        if let Some(pipeline) = self.pipeline.take() {
                            pipeline.stop();
                        }
                        if let Some(sf) = &mut self.session_file {
                            if let Err(e) = sf.flush_provisionals(&self.entries) {
                                log::error!("session file flush failed: {e}");
                            }
                        }
                        self.session_file = None;
                        self.is_recording = false;
                        self.status_rx = None;
                        self.system_status = SystemAudioStatus::Disabled;
                    } else {
                        match AudioPipeline::start(
                            self.transcript_tx.clone(),
                            self.egui_ctx.clone(),
                            Arc::clone(&self.preview_engine),
                            Arc::clone(&self.confirmed_engine),
                            self.current_settings.selected_apps.clone(),
                        ) {
                            Ok((pipeline, status_rx)) => {
                                self.pipeline = Some(pipeline);
                                self.status_rx = Some(status_rx);
                                self.is_recording = true;
                                match SessionFile::create() {
                                    Ok(sf) => {
                                        log::info!("Session file: {}", sf.path().display());
                                        self.session_file = Some(sf);
                                    }
                                    Err(e) => log::error!("Failed to create session file: {e}"),
                                }
                            }
                            Err(e) => log::error!("Failed to start pipeline: {e}"),
                        }
                    }
                }

                // Show why Start is disabled when model is not ready.
                if !model_ready && !self.is_recording {
                    let choice = &self.current_settings.confirmed_engine;
                    match self.model_states.get(choice) {
                        Some(ModelUiState::Downloading {
                            files_done,
                            total,
                            ..
                        }) => {
                            ui.colored_label(
                                egui::Color32::YELLOW,
                                format!("Downloading model… ({files_done}/{total} files)"),
                            );
                        }
                        Some(ModelUiState::Error(msg)) => {
                            ui.colored_label(
                                egui::Color32::RED,
                                format!("Download failed: {msg}"),
                            );
                        }
                        _ => {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 140, 0),
                                format!(
                                    "Model '{}' not downloaded — open Settings to download it.",
                                    choice
                                ),
                            );
                        }
                    }
                }

                if self.is_recording {
                    ui.label("● Mic");
                    match &self.system_status {
                        SystemAudioStatus::Running => {
                            ui.label("● System");
                        }
                        SystemAudioStatus::Reconnecting => {
                            ui.colored_label(
                                egui::Color32::YELLOW,
                                "System audio lost — reconnecting…",
                            );
                        }
                        SystemAudioStatus::MicOnly => {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 140, 0),
                                "⚠ System audio unavailable (mic only)",
                            );
                        }
                        SystemAudioStatus::Disabled => {}
                    }
                }

                ui.separator();

                if !self.entries.is_empty() && ui.button("Export").clicked() {
                    let text: String = self.entries.iter().map(format_line).collect();
                    ui.ctx().copy_text(text.clone());
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Text", &["txt"])
                        .set_file_name("transcript.txt")
                        .save_file()
                    {
                        if let Err(e) = std::fs::write(&path, &text) {
                            log::error!("Export failed: {e}");
                        }
                    }
                }

                ui.separator();

                // Engine dropdown — disabled while a swap is in progress.
                let switching = self.is_switching_engine;
                let mut engine_to_swap: Option<EngineChoice> = None;
                ui.add_enabled_ui(!switching, |ui| {
                    egui::ComboBox::from_id_salt("confirmed_engine")
                        .selected_text(self.current_settings.confirmed_engine.to_string())
                        .show_ui(ui, |ui| {
                            for choice in [
                                EngineChoice::WhisperTiny,
                                EngineChoice::WhisperBase,
                                EngineChoice::WhisperLargeV3Turbo,
                                EngineChoice::MoonshineTiny,
                            ] {
                                let selected = self.current_settings.confirmed_engine == choice;
                                if ui.selectable_label(selected, choice.to_string()).clicked()
                                    && !selected
                                {
                                    engine_to_swap = Some(choice);
                                }
                            }
                        });
                });
                if switching {
                    ui.label("Switching model…");
                }
                if let Some(choice) = engine_to_swap {
                    self.current_settings.confirmed_engine = choice.clone();
                    if let Err(e) = settings::save(&self.current_settings) {
                        log::error!("Failed to save settings: {e}");
                    }
                    if self
                        .model_states
                        .get(&choice)
                        .map(|s| s.is_ready())
                        .unwrap_or(false)
                    {
                        self.start_engine_swap(choice);
                    }
                    // If not ready, user needs to download from Settings first.
                }

                ui.separator();

                let settings_label = if self.show_settings {
                    "Hide Settings"
                } else {
                    "Settings"
                };
                if ui.button(settings_label).clicked() {
                    if !self.show_settings && self.running_apps.is_empty() {
                        self.refresh_running_apps();
                    }
                    self.show_settings = !self.show_settings;
                }
            });
        });

        if self.show_settings {
            egui::Panel::left("settings_panel").show(ui, |ui| {
                ui.heading("Settings");
                ui.separator();

                // ── System audio apps ──────────────────────────────────────
                ui.label("System audio apps (takes effect on next Start):");
                ui.add_space(4.0);

                let mut changed = false;
                for app in &self.running_apps {
                    let bundle_id = &app.bundle_id;
                    let mut checked = self.current_settings.selected_apps.contains(bundle_id);
                    let label = format!("{} ({})", app.name, bundle_id);
                    if ui.checkbox(&mut checked, label).changed() {
                        if checked {
                            self.current_settings.selected_apps.push(bundle_id.clone());
                        } else {
                            self.current_settings.selected_apps.retain(|id| id != bundle_id);
                        }
                        changed = true;
                    }
                }
                if self.running_apps.is_empty() {
                    ui.label("No running GUI apps found.");
                    ui.label("(Build buddy-sck-helper first.)");
                }
                ui.add_space(4.0);
                if ui.button("Refresh").clicked() {
                    self.refresh_running_apps();
                }
                if changed {
                    if let Err(e) = settings::save(&self.current_settings) {
                        log::error!("Failed to save settings: {e}");
                    }
                }

                ui.separator();

                // ── Model management ───────────────────────────────────────
                ui.heading("Models");
                ui.add_space(4.0);

                let all_choices = [
                    EngineChoice::WhisperTiny,
                    EngineChoice::WhisperBase,
                    EngineChoice::WhisperLargeV3Turbo,
                    EngineChoice::MoonshineTiny,
                ];

                let mut to_download: Option<EngineChoice> = None;
                let mut to_delete: Option<EngineChoice> = None;

                egui::Grid::new("models_grid")
                    .num_columns(3)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for choice in &all_choices {
                            let spec = models::model_spec(choice);
                            let state = self
                                .model_states
                                .get(choice)
                                .cloned()
                                .unwrap_or(ModelUiState::NeedsDownload);

                            // Column 1: engine name
                            ui.label(choice.to_string());

                            // Column 2: status + size
                            match &state {
                                ModelUiState::Ready => {
                                    let size_str = models::cached_size_bytes(choice)
                                        .map(models::format_bytes)
                                        .unwrap_or_else(|| spec.size_hint.to_string());
                                    ui.colored_label(
                                        egui::Color32::GREEN,
                                        format!("✓ Ready  {size_str}"),
                                    );
                                }
                                ModelUiState::NeedsDownload => {
                                    ui.colored_label(
                                        egui::Color32::GRAY,
                                        format!("Not downloaded  {}", spec.size_hint),
                                    );
                                }
                                ModelUiState::Downloading {
                                    files_done,
                                    total,
                                    current,
                                } => {
                                    let short_name = current
                                        .rsplit('/')
                                        .next()
                                        .unwrap_or(current.as_str());
                                    ui.colored_label(
                                        egui::Color32::YELLOW,
                                        format!(
                                            "Downloading {files_done}/{total}  {short_name}"
                                        ),
                                    );
                                }
                                ModelUiState::Error(msg) => {
                                    ui.colored_label(
                                        egui::Color32::RED,
                                        format!("Error: {msg}"),
                                    );
                                }
                            }

                            // Column 3: action button
                            match &state {
                                ModelUiState::Ready => {
                                    if ui.button("Delete").clicked() {
                                        to_delete = Some(choice.clone());
                                    }
                                }
                                ModelUiState::NeedsDownload | ModelUiState::Error(_) => {
                                    if ui.button("Download").clicked() {
                                        to_download = Some(choice.clone());
                                    }
                                }
                                ModelUiState::Downloading { .. } => {
                                    ui.add_enabled(false, egui::Button::new("Downloading…"));
                                }
                            }

                            ui.end_row();
                        }
                    });

                if let Some(choice) = to_download {
                    self.start_download(choice);
                }
                if let Some(choice) = to_delete {
                    if let Err(e) = models::delete(&choice) {
                        log::error!("Failed to delete model {choice}: {e}");
                    } else {
                        self.model_states.insert(choice.clone(), ModelUiState::NeedsDownload);
                        // Replace the corresponding engine slot with a stub.
                        if choice == self.current_settings.confirmed_engine {
                            *self.confirmed_engine.lock().unwrap() = Box::new(StubEngine);
                        }
                        if choice == EngineChoice::MoonshineTiny {
                            *self.preview_engine.lock().unwrap() = Box::new(StubEngine);
                        }
                    }
                }
            });
        }

        egui::CentralPanel::default().show(ui, |ui| {
            let scroll_output = egui::ScrollArea::vertical()
                .auto_shrink(false)
                .stick_to_bottom(self.auto_scroll)
                .show(ui, |ui| {
                    if self.entries.is_empty() {
                        if !self.confirmed_model_ready() {
                            ui.label("Download the selected model in Settings to get started.");
                        } else {
                            ui.label("Press Start and speak into your microphone.");
                        }
                    } else {
                        for entry in &self.entries {
                            let dt: DateTime<Local> = entry.timestamp.into();
                            let time_str = dt.format("%H:%M:%S").to_string();

                            let text_color = if entry.state == EntryState::Provisional {
                                ui.visuals().weak_text_color()
                            } else {
                                ui.visuals().text_color()
                            };

                            let label = egui::RichText::new(format!(
                                "[{}] {}: {}",
                                time_str, entry.speaker, entry.text
                            ))
                            .color(text_color);

                            match entry.speaker {
                                Speaker::You => {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::TOP),
                                        |ui| {
                                            ui.label(label);
                                        },
                                    );
                                }
                                Speaker::Them => {
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::TOP),
                                        |ui| {
                                            ui.label(label);
                                        },
                                    );
                                }
                            }
                        }
                    }
                });

            let at_bottom = scroll_output.state.offset.y + scroll_output.inner_rect.height()
                >= scroll_output.content_size.y - 2.0;
            if at_bottom {
                self.auto_scroll = true;
            } else if ui.input(|i| i.smooth_scroll_delta.y != 0.0) {
                self.auto_scroll = false;
            }
        });
    }
}
