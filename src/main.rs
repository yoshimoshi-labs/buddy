mod app;
mod audio;
mod engine;
mod models;
mod onboarding;
mod settings;
mod transcript;

use onboarding::OnboardingWizard;

enum AppMode {
    Onboarding(OnboardingWizard),
    Main(app::BuddyApp),
}

struct TopLevelApp {
    mode: AppMode,
    settings: settings::Settings,
}

impl TopLevelApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let s = settings::load();
        let mode = if s.onboarding_complete {
            AppMode::Main(app::BuddyApp::from_ctx(cc.egui_ctx.clone()))
        } else {
            AppMode::Onboarding(OnboardingWizard::new(&s, cc.egui_ctx.clone()))
        };
        Self { mode, settings: s }
    }
}

impl eframe::App for TopLevelApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        match &mut self.mode {
            AppMode::Onboarding(wizard) => {
                wizard.logic(ctx);
                if wizard.is_complete() {
                    self.mode = AppMode::Main(app::BuddyApp::from_ctx(ctx.clone()));
                }
            }
            AppMode::Main(main) => main.logic(ctx, frame),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match &mut self.mode {
            AppMode::Onboarding(wizard) => wizard.show(ui, &mut self.settings),
            AppMode::Main(main) => main.ui(ui, frame),
        }
    }
}

fn main() -> eframe::Result {
    env_logger::init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Buddy")
            .with_inner_size([640.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Buddy",
        options,
        Box::new(|cc| Ok(Box::new(TopLevelApp::new(cc)))),
    )
}
