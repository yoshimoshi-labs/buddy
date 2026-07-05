mod commands;
mod state;

use std::sync::{Arc, Mutex};

use commands::*;
use state::AppState;
use tauri::Manager;

pub fn run() {
    env_logger::init();
    tauri::Builder::default()
        .manage(Arc::new(Mutex::new(AppState::new())))
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            list_running_apps,
            start_recording,
            pause_recording,
            resume_recording,
            stop_recording,
            get_model_states,
            download_model,
            delete_model,
            swap_engine,
            save_custom_whisper,
            remove_custom_whisper,
            export_transcript,
            reset_transcript,
            open_system_settings,
            check_permissions,
            get_plugins,
            invoke_plugin,
            rerun_plugin,
            get_sidecar_threads,
        ])
        // ggml-metal registers a C++ static destructor that asserts all Metal render
        // sets are empty on exit, but whisper.cpp doesn't drain them — causing a crash
        // on window close. Bypassing static destructors via process::exit avoids it.
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { .. } => {
                let state = window.state::<Arc<Mutex<AppState>>>();
                let (pipeline, entries, mut session_file) = {
                    let mut s = state.lock().unwrap();
                    s.is_recording = false;
                    (s.pipeline.take(), s.entries.clone(), s.session_file.take())
                };
                if let Some(p) = pipeline {
                    p.stop();
                }
                if let Some(ref mut sf) = session_file {
                    if let Err(e) = sf.flush_provisionals(&entries) {
                        log::error!("session file flush on close failed: {e}");
                    }
                }
            }
            tauri::WindowEvent::Destroyed => std::process::exit(0),
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("tauri run failed");
}
