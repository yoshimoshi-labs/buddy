//! Recording lifecycle commands. Status/audio events are emitted by
//! `RecordingService` itself, so these are pure control calls.

use std::sync::Arc;

use tauri::State;

use buddy::services::App;
use buddy::session::Format;

#[tauri::command]
pub fn start_recording(state: State<'_, App>) -> Result<(), String> {
    // §8 mutual exclusion: the confirmed engine slot is shared with the file
    // transcription batch, so the two can't run at once.
    if state.file_transcription.is_active() {
        return Err("Wait for the file transcription batch to finish before recording".to_string());
    }
    // The engine is chosen and (for Whisper) its models loaded lazily by the
    // factory on the pipeline thread; the Apple path loads no models. Models only
    // occupy memory while recording, and are freed when the pipeline stops.
    state.recording.start(Arc::clone(&state.models), state.settings.get())
}

#[tauri::command]
pub fn pause_recording(state: State<'_, App>) -> Result<(), String> {
    state.recording.pause()
}

#[tauri::command]
pub fn resume_recording(state: State<'_, App>) -> Result<(), String> {
    state.recording.resume()
}

#[tauri::command]
pub fn stop_recording(state: State<'_, App>) -> Result<Option<String>, String> {
    // Blocks until the pipeline is torn down and the session is marked Idle.
    state.recording.stop()?;

    // Compact the session snapshot so it is clean in history before any export.
    state.session.compact();

    if state.settings.get().auto_export {
        let text = state.session.render(Format::Txt);
        if !text.is_empty() {
            match buddy::transcript::write_to_default_location(&text) {
                Ok(path) => return Ok(Some(path.to_string_lossy().to_string())),
                Err(e) => {
                    log::error!("auto-export failed: {e}");
                    return Err(format!("Auto-export failed: {e}"));
                }
            }
        }
    }
    Ok(None)
}
