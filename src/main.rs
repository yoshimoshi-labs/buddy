mod app;
mod audio;
mod engine;
mod models;
mod onboarding;
mod settings;
mod transcript;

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
        Box::new(|cc| Ok(Box::new(app::BuddyApp::new(cc)))),
    )
}
