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
            get_session,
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
            edit_entry,
            add_note,
            update_note,
            delete_note,
            move_note,
            open_system_settings,
            check_permissions,
            get_plugins,
            get_all_plugins,
            invoke_plugin,
            rerun_plugin,
        ])
        // ggml-metal registers a C++ static destructor that asserts all Metal render
        // sets are empty on exit, but whisper.cpp doesn't drain them — causing a crash
        // on window close. Bypassing static destructors via process::exit avoids it.
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { .. } => {
                let state = window.state::<Arc<Mutex<AppState>>>();
                let (pipeline, export_text) = {
                    let mut s = state.lock().unwrap();
                    s.shutting_down.store(true, Ordering::SeqCst);
                    let auto_export = s.settings.auto_export && s.is_recording;
                    s.is_recording = false;
                    s.is_paused = false;
                    let export_text = if auto_export {
                        Some(buddy::session::render(&s.session, buddy::session::Format::Txt))
                    } else {
                        None
                    };
                    (s.pipeline.take(), export_text)
                };
                if let Some(p) = pipeline {
                    p.stop();
                }
                if let Some(text) = export_text {
                    if !text.is_empty() {
                        if let Err(e) = buddy::transcript::write_to_default_location(&text) {
                            log::error!("auto-export on close failed: {e}");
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
