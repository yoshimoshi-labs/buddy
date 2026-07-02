use std::sync::{mpsc, Arc, Mutex};

use chrono::{DateTime, Local};

use crate::audio::pipeline::AudioPipeline;
use crate::engine::{
    moonshine::{resolve_moonshine_models, MoonshineEngine},
    whisper::{resolve_whisper_model, StubEngine, WhisperEngine},
    TranscriptionEngine,
};
use crate::transcript::{upsert_entry, TranscriptEntry};

pub struct BuddyApp {
    pipeline: Option<AudioPipeline>,
    transcript_rx: mpsc::Receiver<TranscriptEntry>,
    transcript_tx: mpsc::Sender<TranscriptEntry>,
    entries: Vec<TranscriptEntry>,
    is_recording: bool,
    preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    egui_ctx: egui::Context,
}

impl BuddyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, rx) = mpsc::channel::<TranscriptEntry>();

        let preview_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));
        let confirmed_engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));

        // Background loader: Moonshine tiny → preview slot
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

        // Background loader: Whisper large-v3-turbo → confirmed slot
        let confirmed_slot = Arc::clone(&confirmed_engine);
        std::thread::Builder::new()
            .name("whisper-loader".into())
            .spawn(move || match resolve_whisper_model("large-v3-turbo") {
                Ok(path) => match WhisperEngine::load(&path, "large-v3-turbo") {
                    Ok(real) => {
                        *confirmed_slot.lock().unwrap() = Box::new(real);
                        log::info!("Whisper large-v3-turbo model loaded");
                    }
                    Err(e) => log::error!("Failed to load Whisper model: {e}"),
                },
                Err(e) => log::error!("Failed to resolve Whisper model: {e}"),
            })
            .expect("failed to spawn whisper-loader thread");

        Self {
            pipeline: None,
            transcript_rx: rx,
            transcript_tx: tx,
            entries: Vec::new(),
            is_recording: false,
            preview_engine,
            confirmed_engine,
            egui_ctx: cc.egui_ctx.clone(),
        }
    }
}

impl eframe::App for BuddyApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(entry) = self.transcript_rx.try_recv() {
            upsert_entry(&mut self.entries, entry);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Buddy");
                ui.separator();

                let label = if self.is_recording { "Stop" } else { "Start" };
                if ui.button(label).clicked() {
                    if self.is_recording {
                        if let Some(pipeline) = self.pipeline.take() {
                            pipeline.stop();
                        }
                        self.is_recording = false;
                    } else {
                        match AudioPipeline::start(
                            self.transcript_tx.clone(),
                            self.egui_ctx.clone(),
                            Arc::clone(&self.preview_engine),
                            Arc::clone(&self.confirmed_engine),
                        ) {
                            Ok(pipeline) => {
                                self.pipeline = Some(pipeline);
                                self.is_recording = true;
                            }
                            Err(e) => log::error!("Failed to start pipeline: {e}"),
                        }
                    }
                }

                if self.is_recording {
                    ui.label("● Recording");
                }
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if self.entries.is_empty() {
                        ui.label("Press Start and speak into your microphone.");
                    } else {
                        for entry in &self.entries {
                            let dt: DateTime<Local> = entry.timestamp.into();
                            let time_str = dt.format("%H:%M:%S").to_string();
                            ui.label(format!(
                                "[{}] {}: {}",
                                time_str, entry.speaker, entry.text
                            ));
                        }
                    }
                });
        });
    }
}
