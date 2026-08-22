mod commands;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use commands::*;
use tauri::{AppHandle, Emitter, Manager};

use buddy::services::{App, EventSink};
use buddy::session::Format;

/// Bridges the service layer's [`EventSink`] onto the Tauri event bus.
struct TauriSink {
    handle: AppHandle,
}

impl EventSink for TauriSink {
    fn emit_json(&self, event: &str, payload: serde_json::Value) {
        self.handle.emit(event, payload).ok();
    }
}

pub fn run() {
    env_logger::init();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // The AppHandle only exists here, so services (which emit through
            // it) are constructed in setup rather than at `.manage()` time.
            let sink: Arc<dyn EventSink> = Arc::new(TauriSink { handle: app.handle().clone() });
            app.manage(App::new(sink));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_session,
            get_settings,
            save_settings,
            get_api_key_status,
            set_api_key,
            get_ollama_endpoint,
            set_ollama_endpoint,
            list_running_apps,
            start_recording,
            pause_recording,
            resume_recording,
            stop_recording,
            get_model_states,
            download_model,
            delete_model,
            swap_engine,
            swap_preview_engine,
            save_custom_whisper,
            remove_custom_whisper,
            export_transcript,
            reset_transcript,
            add_note_item,
            update_item,
            delete_item,
            move_item,
            delete_thread,
            toggle_keychain_storage,
            open_system_settings,
            apple_transcription_available,
            check_permissions,
            get_plugins,
            get_all_plugins,
            save_plugin,
            delete_plugin,
            invoke_plugin,
            rerun_plugin,
            list_sessions,
            load_session,
            rename_session,
            delete_session,
            export_session,
            restore_session,
            start_file_batch,
            scan_media_folder,
            cancel_file_job,
            cancel_file_batch,
            file_batch_status,
            clear_file_jobs,
            get_folder_watch,
            add_watch_rule,
            update_watch_rule,
            set_watch_rule_enabled,
            delete_watch_rule,
        ])
        // ggml-metal registers a C++ static destructor that asserts all Metal render
        // sets are empty on exit, but whisper.cpp doesn't drain them — causing a crash
        // on window close. Bypassing static destructors via process::exit avoids it.
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { .. } => {
                let app = window.state::<App>();
                app.shutting_down.store(true, Ordering::SeqCst);
                // Stop the watcher's worker thread and abort any in-flight file.
                app.folder_watch.stop();

                // Render before stopping, matching the prior close behavior.
                let settings = app.settings.get();
                let export_text = if settings.auto_export && app.recording.is_recording() {
                    Some(app.session.render(Format::Txt))
                } else {
                    None
                };
                app.recording.stop_if_running();

                // Compact the current session so it appears cleanly in history.
                app.session.compact();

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
