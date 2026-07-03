use std::sync::mpsc;

use crate::models::{self, DownloadEvent};
use crate::settings::{self, EngineChoice, RunningApp, Settings};

// ─── permission ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum PermissionStatus {
    Unknown,
    Checking,
    Granted,
    Denied,
}

// ─── model state (local, single-engine) ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum OnboardModelState {
    Ready,
    NeedsDownload,
    Downloading { files_done: usize, total: usize, current: String },
    Error(String),
}

impl OnboardModelState {
    pub fn is_ready(&self) -> bool {
        matches!(self, OnboardModelState::Ready)
    }
}

// ─── advancement logic (pure, testable without egui) ─────────────────────────

/// Returns true when the given step can be advanced past.
pub fn can_advance(
    step: usize,
    mic: &PermissionStatus,
    screen: &PermissionStatus,
    model: &OnboardModelState,
) -> bool {
    match step {
        0 => *mic == PermissionStatus::Granted,
        // Screen recording is optional — denied still lets the user continue in mic-only mode.
        1 => matches!(screen, PermissionStatus::Granted | PermissionStatus::Denied),
        2 => model.is_ready(),
        3 => true,
        _ => false,
    }
}

// ─── wizard ──────────────────────────────────────────────────────────────────

pub struct OnboardingWizard {
    pub step: usize,
    // Step 1: Mic
    pub mic_status: PermissionStatus,
    mic_rx: Option<mpsc::Receiver<bool>>,
    // Step 2: Screen Recording
    pub screen_status: PermissionStatus,
    screen_rx: Option<mpsc::Receiver<(bool, Vec<RunningApp>)>>,
    // Step 3: Model
    pub engine_choice: EngineChoice,
    pub model_state: OnboardModelState,
    model_event_tx: mpsc::Sender<DownloadEvent>,
    model_event_rx: mpsc::Receiver<DownloadEvent>,
    // Step 4: App selection
    pub running_apps: Vec<RunningApp>,
    pub selected_apps: Vec<String>,
    // Completion
    complete: bool,
    egui_ctx: egui::Context,
}

impl OnboardingWizard {
    pub fn new(settings: &Settings, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<DownloadEvent>();
        let engine_choice = settings.confirmed_engine.clone();
        let model_state = match models::check_status(&engine_choice) {
            models::ModelStatus::Ready => OnboardModelState::Ready,
            models::ModelStatus::NeedsDownload => OnboardModelState::NeedsDownload,
        };
        Self {
            step: 0,
            mic_status: PermissionStatus::Unknown,
            mic_rx: None,
            screen_status: PermissionStatus::Unknown,
            screen_rx: None,
            engine_choice,
            model_state,
            model_event_tx: tx,
            model_event_rx: rx,
            running_apps: Vec::new(),
            selected_apps: settings.selected_apps.clone(),
            complete: false,
            egui_ctx: ctx,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }

    pub fn logic(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.mic_rx {
            if let Ok(granted) = rx.try_recv() {
                self.mic_status = if granted {
                    PermissionStatus::Granted
                } else {
                    PermissionStatus::Denied
                };
                self.mic_rx = None;
                ctx.request_repaint();
            }
        }

        if let Some(rx) = &self.screen_rx {
            if let Ok((granted, apps)) = rx.try_recv() {
                self.screen_status = if granted {
                    PermissionStatus::Granted
                } else {
                    PermissionStatus::Denied
                };
                if !apps.is_empty() {
                    self.running_apps = apps;
                }
                self.screen_rx = None;
                ctx.request_repaint();
            }
        }

        while let Ok(event) = self.model_event_rx.try_recv() {
            match event {
                DownloadEvent::FileStarted { index, total, filename } => {
                    self.model_state = OnboardModelState::Downloading {
                        files_done: index,
                        total,
                        current: filename,
                    };
                }
                DownloadEvent::FileDone { index } => {
                    if let OnboardModelState::Downloading { total, current, .. } = &self.model_state {
                        let total = *total;
                        let current = current.clone();
                        self.model_state = OnboardModelState::Downloading {
                            files_done: index + 1,
                            total,
                            current,
                        };
                    }
                }
                DownloadEvent::Done => {
                    self.model_state = OnboardModelState::Ready;
                }
                DownloadEvent::Error(msg) => {
                    self.model_state = OnboardModelState::Error(msg);
                }
            }
            ctx.request_repaint();
        }
    }

    fn start_mic_probe(&mut self) {
        if self.mic_status == PermissionStatus::Checking {
            return;
        }
        self.mic_status = PermissionStatus::Checking;
        let (tx, rx) = mpsc::channel::<bool>();
        self.mic_rx = Some(rx);
        let ctx = self.egui_ctx.clone();
        std::thread::Builder::new()
            .name("mic-probe".into())
            .spawn(move || {
                let granted = probe_mic();
                let _ = tx.send(granted);
                ctx.request_repaint();
            })
            .expect("failed to spawn mic-probe thread");
    }

    fn start_screen_probe(&mut self) {
        if self.screen_status == PermissionStatus::Checking {
            return;
        }
        self.screen_status = PermissionStatus::Checking;
        let (tx, rx) = mpsc::channel::<(bool, Vec<RunningApp>)>();
        self.screen_rx = Some(rx);
        let ctx = self.egui_ctx.clone();
        std::thread::Builder::new()
            .name("screen-probe".into())
            .spawn(move || {
                let apps = settings::list_running_apps();
                let granted = !apps.is_empty();
                let _ = tx.send((granted, apps));
                ctx.request_repaint();
            })
            .expect("failed to spawn screen-probe thread");
    }

    fn start_download(&mut self) {
        if matches!(self.model_state, OnboardModelState::Downloading { .. }) {
            return;
        }
        let total = models::model_spec(&self.engine_choice).files.len();
        self.model_state = OnboardModelState::Downloading {
            files_done: 0,
            total,
            current: String::new(),
        };
        let tx = self.model_event_tx.clone();
        let ctx = self.egui_ctx.clone();
        let choice = self.engine_choice.clone();
        std::thread::Builder::new()
            .name(format!("onboard-download-{choice}"))
            .spawn(move || {
                if let Err(e) = models::download(&choice, &tx) {
                    let _ = tx.send(DownloadEvent::Error(e.to_string()));
                }
                ctx.request_repaint();
            })
            .expect("failed to spawn download thread");
    }

    /// Renders the wizard. Call `logic()` from eframe's `logic()` hook each frame first.
    /// Returns nothing; call `is_complete()` to check if the wizard has finished.
    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Settings) {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading("Welcome to Buddy");
            ui.add_space(12.0);

            let steps = ["Microphone", "Screen Recording", "Model", "Apps"];
            ui.horizontal(|ui| {
                for (i, name) in steps.iter().enumerate() {
                    if i < self.step {
                        ui.colored_label(egui::Color32::GREEN, format!("✓ {name}"));
                    } else if i == self.step {
                        ui.strong(*name);
                    } else {
                        ui.colored_label(egui::Color32::GRAY, *name);
                    }
                    if i < steps.len() - 1 {
                        ui.colored_label(egui::Color32::GRAY, "›");
                    }
                }
            });

            ui.add_space(24.0);
            ui.separator();
            ui.add_space(16.0);

            // Snapshot current state for can_advance check (avoids borrow issues).
            let can_adv = can_advance(
                self.step,
                &self.mic_status,
                &self.screen_status,
                &self.model_state,
            );

            match self.step {
                0 => self.show_mic_step(ui),
                1 => self.show_screen_step(ui),
                2 => self.show_model_step(ui),
                3 => self.show_apps_step(ui),
                _ => {}
            }

            ui.add_space(16.0);
            ui.separator();
            ui.add_space(8.0);

            let mut advance = false;
            ui.horizontal(|ui| {
                if self.step > 0 && ui.button("← Back").clicked() {
                    self.step -= 1;
                }
                let is_last = self.step == 3;
                let label = if is_last { "Finish Setup" } else { "Next →" };
                if ui.add_enabled(can_adv, egui::Button::new(label)).clicked() {
                    advance = true;
                }
            });

            if advance {
                if self.step == 3 {
                    settings.selected_apps = self.selected_apps.clone();
                    settings.onboarding_complete = true;
                    if let Err(e) = settings::save(settings) {
                        log::error!("Failed to save onboarding completion: {e}");
                    }
                    self.complete = true;
                } else {
                    self.step += 1;
                }
            }
        });
    }

    fn show_mic_step(&mut self, ui: &mut egui::Ui) {
        ui.label("Buddy needs microphone access to transcribe your speech.");
        ui.add_space(12.0);

        match &self.mic_status {
            PermissionStatus::Unknown => {
                ui.label("Click the button below. macOS will prompt for access.");
                ui.add_space(8.0);
                if ui.button("Grant Microphone Access").clicked() {
                    self.start_mic_probe();
                }
            }
            PermissionStatus::Checking => {
                ui.label("Checking microphone permission…");
                ui.spinner();
            }
            PermissionStatus::Granted => {
                ui.colored_label(egui::Color32::GREEN, "✓ Microphone access granted");
            }
            PermissionStatus::Denied => {
                ui.colored_label(egui::Color32::RED, "Microphone access denied.");
                ui.add_space(4.0);
                ui.label(
                    "Open System Settings → Privacy & Security → Microphone \
                     and enable Buddy, then click Check Again.",
                );
                ui.add_space(8.0);
                if ui.button("Open System Settings").clicked() {
                    open_url(
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
                    );
                }
                ui.add_space(4.0);
                if ui.button("Check Again").clicked() {
                    self.start_mic_probe();
                }
            }
        }
    }

    fn show_screen_step(&mut self, ui: &mut egui::Ui) {
        ui.label("Buddy needs Screen Recording permission to capture audio from meeting apps.");
        ui.label("This lets Buddy transcribe what other participants say.");
        ui.add_space(12.0);

        match &self.screen_status {
            PermissionStatus::Unknown => {
                ui.label("Click the button below. macOS will prompt for access.");
                ui.add_space(8.0);
                if ui.button("Grant Screen Recording Access").clicked() {
                    self.start_screen_probe();
                }
            }
            PermissionStatus::Checking => {
                ui.label("Checking Screen Recording permission…");
                ui.spinner();
            }
            PermissionStatus::Granted => {
                ui.colored_label(egui::Color32::GREEN, "✓ Screen Recording access granted");
            }
            PermissionStatus::Denied => {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 140, 0),
                    "Screen Recording not detected.",
                );
                ui.add_space(4.0);
                ui.label(
                    "Without this, Buddy will work in mic-only mode \
                     (your speech only, no participants).",
                );
                ui.label(
                    "To enable: System Settings → Privacy & Security → Screen Recording → enable Buddy.",
                );
                ui.add_space(8.0);
                if ui.button("Open System Settings").clicked() {
                    open_url(
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                    );
                }
                ui.add_space(4.0);
                if ui.button("Check Again").clicked() {
                    self.start_screen_probe();
                }
                ui.add_space(8.0);
                ui.label("You can continue in mic-only mode by clicking Next →.");
            }
        }
    }

    fn show_model_step(&mut self, ui: &mut egui::Ui) {
        ui.strong("Headphones recommended");
        ui.label(
            "Wear headphones during meetings to prevent audio from \
             the speakers being picked up by your microphone.",
        );
        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);

        ui.label(format!(
            "Transcription model: {}",
            self.engine_choice
        ));
        ui.add_space(8.0);

        match &self.model_state {
            OnboardModelState::Ready => {
                ui.colored_label(egui::Color32::GREEN, "✓ Model ready");
            }
            OnboardModelState::NeedsDownload => {
                let spec = models::model_spec(&self.engine_choice);
                ui.label(format!("Download size: {}", spec.size_hint));
                ui.add_space(4.0);
                if ui.button("Download Model").clicked() {
                    self.start_download();
                }
            }
            OnboardModelState::Downloading { files_done, total, current } => {
                let name = current.rsplit('/').next().unwrap_or(current.as_str());
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!("Downloading… ({files_done}/{total})  {name}"),
                );
                ui.spinner();
            }
            OnboardModelState::Error(msg) => {
                ui.colored_label(egui::Color32::RED, format!("Download failed: {msg}"));
                ui.add_space(4.0);
                if ui.button("Retry").clicked() {
                    self.start_download();
                }
            }
        }
    }

    fn show_apps_step(&mut self, ui: &mut egui::Ui) {
        ui.label("Select which meeting apps Buddy should capture audio from:");
        ui.label("(You can change this later in Settings.)");
        ui.add_space(12.0);

        if self.running_apps.is_empty() {
            ui.colored_label(egui::Color32::GRAY, "No running apps found.");
            ui.label("Start your meeting app and click Refresh, or skip this step.");
        } else {
            for app in &self.running_apps {
                let mut checked = self.selected_apps.contains(&app.bundle_id);
                if ui
                    .checkbox(&mut checked, format!("{} ({})", app.name, app.bundle_id))
                    .changed()
                {
                    if checked {
                        self.selected_apps.push(app.bundle_id.clone());
                    } else {
                        self.selected_apps.retain(|id| id != &app.bundle_id);
                    }
                }
            }
        }

        ui.add_space(8.0);
        if ui.button("Refresh").clicked() {
            self.running_apps = settings::list_running_apps();
        }
    }
}

// ─── platform helpers ─────────────────────────────────────────────────────────

/// Probes mic permission by briefly opening a cpal input stream.
/// macOS will show the permission dialog on first call if not yet determined.
/// Returns true if audio data was received (permission granted).
fn probe_mic() -> bool {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = match host.default_input_device() {
        Some(d) => d,
        None => return false,
    };
    let config = match device.default_input_config() {
        Ok(c) => c,
        Err(_) => return false,
    };
    let (tx, rx) = mpsc::channel::<bool>();
    let tx_err = tx.clone();
    let stream = device.build_input_stream(
        &config.into(),
        move |_: &[f32], _| {
            let _ = tx.send(true);
        },
        move |e| {
            log::warn!("mic probe error: {e}");
            let _ = tx_err.send(false);
        },
        Some(std::time::Duration::from_secs(1)),
    );
    match stream {
        Ok(s) => {
            if s.play().is_err() {
                return false;
            }
            rx.recv_timeout(std::time::Duration::from_millis(800))
                .unwrap_or(false)
        }
        Err(_) => false,
    }
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("open").arg(url).spawn();
}

// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── can_advance logic ──────────────────────────────────────────────────────

    #[test]
    fn mic_step_blocks_until_granted() {
        for status in [PermissionStatus::Unknown, PermissionStatus::Checking, PermissionStatus::Denied] {
            assert!(
                !can_advance(0, &status, &PermissionStatus::Unknown, &OnboardModelState::NeedsDownload),
                "step 0 should be blocked with mic={status:?}"
            );
        }
        assert!(can_advance(
            0,
            &PermissionStatus::Granted,
            &PermissionStatus::Unknown,
            &OnboardModelState::NeedsDownload,
        ));
    }

    #[test]
    fn screen_step_allows_advance_even_if_denied() {
        assert!(can_advance(
            1,
            &PermissionStatus::Granted,
            &PermissionStatus::Denied,
            &OnboardModelState::NeedsDownload,
        ));
        assert!(can_advance(
            1,
            &PermissionStatus::Granted,
            &PermissionStatus::Granted,
            &OnboardModelState::NeedsDownload,
        ));
        assert!(
            !can_advance(
                1,
                &PermissionStatus::Granted,
                &PermissionStatus::Unknown,
                &OnboardModelState::NeedsDownload,
            ),
            "Unknown screen status should block"
        );
        assert!(
            !can_advance(
                1,
                &PermissionStatus::Granted,
                &PermissionStatus::Checking,
                &OnboardModelState::NeedsDownload,
            ),
            "Checking screen status should block"
        );
    }

    #[test]
    fn model_step_blocks_until_ready() {
        for state in [
            OnboardModelState::NeedsDownload,
            OnboardModelState::Downloading { files_done: 1, total: 2, current: "file".into() },
            OnboardModelState::Error("oops".into()),
        ] {
            assert!(
                !can_advance(2, &PermissionStatus::Granted, &PermissionStatus::Granted, &state),
                "step 2 should be blocked with model={state:?}"
            );
        }
        assert!(can_advance(
            2,
            &PermissionStatus::Granted,
            &PermissionStatus::Granted,
            &OnboardModelState::Ready,
        ));
    }

    #[test]
    fn apps_step_always_advanceable() {
        assert!(can_advance(
            3,
            &PermissionStatus::Granted,
            &PermissionStatus::Denied,
            &OnboardModelState::NeedsDownload,
        ));
    }

    #[test]
    fn step_ordering_is_sequential() {
        // Steps outside 0-3 never allow advancement.
        for step in [4, 5, 100] {
            assert!(!can_advance(
                step,
                &PermissionStatus::Granted,
                &PermissionStatus::Granted,
                &OnboardModelState::Ready,
            ));
        }
    }
}
