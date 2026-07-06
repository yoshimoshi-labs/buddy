mod commands;
mod state;

use std::sync::atomic::Ordering;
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
            export_transcript_with_notes,
            reset_transcript,
            edit_entry,
            open_system_settings,
            check_permissions,
            get_plugins,
            get_all_plugins,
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
                let (pipeline, entries, auto_export, sidecar_threads) = {
                    let mut s = state.lock().unwrap();
                    s.shutting_down.store(true, Ordering::SeqCst);
                    let auto_export = s.settings.auto_export && s.is_recording;
                    let threads = s.sidecar.as_ref().map(|sc| sc.threads().to_vec()).unwrap_or_default();
                    s.is_recording = false;
                    s.is_paused = false;
                    let sidecar = s.sidecar.take();
                    drop(sidecar);
                    (s.pipeline.take(), s.entries.clone(), auto_export, threads)
                };
                if let Some(p) = pipeline {
                    p.stop();
                }
                if auto_export && !entries.is_empty() {
                    let text: String = entries.iter().map(buddy::transcript::format_line).collect();
                    if let Ok(path) = buddy::transcript::write_to_default_location(&text) {
                        if let Err(e) = buddy::plugins::Sidecar::write_threads_to(&sidecar_threads, &path) {
                            log::error!("sidecar write on close failed: {e}");
                        }
                    }
                }
            }
            // std::process::exit runs C++ static destructors (via __cxa_finalize_ranges),
            // which triggers ggml_metal_rsets_free → ggml_abort. _exit bypasses all of that.
            tauri::WindowEvent::Destroyed => unsafe { libc::_exit(0) },
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("tauri run failed");
}
