mod commands;
mod state;

use std::sync::{Arc, Mutex};

use commands::*;
use state::AppState;

pub fn run() {
    env_logger::init();
    tauri::Builder::default()
        .manage(Arc::new(Mutex::new(AppState::new())))
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            list_running_apps,
            start_recording,
            stop_recording,
            get_model_states,
            download_model,
            delete_model,
            swap_engine,
            export_transcript,
            reset_transcript,
            open_system_settings,
        ])
        .run(tauri::generate_context!())
        .expect("tauri run failed");
}
