use std::sync::{mpsc, Arc, Mutex};

use chrono::{DateTime, Local};

use crate::audio::pipeline::AudioPipeline;
use crate::engine::{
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
    engine: Arc<Mutex<Box<dyn TranscriptionEngine>>>,
    egui_ctx: egui::Context,
}

impl BuddyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, rx) = mpsc::channel::<TranscriptEntry>();
        let engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(StubEngine)));

        let engine_slot = Arc::clone(&engine);
        std::thread::Builder::new()
            .name("model-loader".into())
            .spawn(move || match resolve_whisper_model("large-v3-turbo") {
                Ok(path) => match WhisperEngine::load(&path, "large-v3-turbo") {
                    Ok(real) => {
                        *engine_slot.lock().unwrap() = Box::new(real);
                        log::info!("Whisper base model loaded");
                    }
                    Err(e) => log::error!("Failed to load Whisper model: {e}"),
                },
                Err(e) => log::error!("Failed to resolve Whisper model: {e}"),
            })
            .expect("failed to spawn model-loader thread");

        Self {
            pipeline: None,
            transcript_rx: rx,
            transcript_tx: tx,
            entries: Vec::new(),
            is_recording: false,
            engine,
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
                            Arc::clone(&self.engine),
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
