use std::sync::{mpsc, Arc, Mutex};

use chrono::{DateTime, Local};

use crate::audio::pipeline::AudioPipeline;
use crate::engine::{
    moonshine::{resolve_moonshine_models, MoonshineEngine},
    whisper::{resolve_whisper_model, StubEngine, WhisperEngine},
    TranscriptionEngine,
};
use crate::transcript::{format_line, upsert_entry, EntryState, SessionFile, Speaker, TranscriptEntry};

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
            auto_scroll: true,
            session_file: None,
        }
    }
}

impl eframe::App for BuddyApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
                        if let Some(sf) = &mut self.session_file {
                            if let Err(e) = sf.flush_provisionals(&self.entries) {
                                log::error!("session file flush failed: {e}");
                            }
                        }
                        self.session_file = None;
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

                if self.is_recording {
                    ui.label("● Recording");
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
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let scroll_output = egui::ScrollArea::vertical()
                .auto_shrink(false)
                .stick_to_bottom(self.auto_scroll)
                .show(ui, |ui| {
                    if self.entries.is_empty() {
                        ui.label("Press Start and speak into your microphone.");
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

            // Detect if user scrolled up; re-enable auto-scroll when they return to bottom.
            let at_bottom = scroll_output.state.offset.y + scroll_output.inner_rect.height()
                >= scroll_output.content_size.y - 2.0;
            if at_bottom {
                self.auto_scroll = true;
            } else if ui.input(|i| i.smooth_scroll_delta.y != 0.0)
            {
                self.auto_scroll = false;
            }
        });
    }
}
