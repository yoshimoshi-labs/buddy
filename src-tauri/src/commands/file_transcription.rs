//! Offline (file-upload) transcription commands: thin adapters over
//! [`FileTranscriptionService`]. Native file/folder pickers live in the
//! frontend (Tauri dialog plugin); the paths arrive here already chosen, so the
//! Rust side never opens a dialog.
//!
//! Progress and status ride the existing `session-event` stream
//! ([`SessionEvent::FileJobUpdate`] / [`SessionEvent::FileBatchDone`]); the only
//! pull command is [`file_batch_status`], for initial UI hydration.

use std::path::PathBuf;

use tauri::State;

use buddy::services::{make_file_transcriber, App};
use buddy::session::{FileJobDto, Format};

/// Parse the frontend's export-format string into a [`Format`].
fn parse_format(format: &str) -> Result<Format, String> {
    match format {
        "txt" => Ok(Format::Txt),
        "md" => Ok(Format::Md),
        other => Err(format!("Unknown export format: {other}")),
    }
}

/// Queue `files` and start transcribing them sequentially, writing each result
/// to `output_dir/<stem>.<ext>`. Fails if live recording is active (§8 mutual
/// exclusion) or a batch is already running.
#[tauri::command]
pub fn start_file_batch(
    state: State<'_, App>,
    files: Vec<String>,
    output_dir: String,
    format: String,
) -> Result<Vec<FileJobDto>, String> {
    if state.recording.is_recording() {
        return Err("Stop the live recording before transcribing files".to_string());
    }
    let format = parse_format(&format)?;

    // One factory call is the only place a concrete engine is named. For Whisper
    // it lazily loads the confirmed model (owned by the transcriber, freed when
    // the batch worker drops it); for Apple it resolves the native helper. The
    // Apple path never touches ModelService.
    let settings = state.settings.get();
    let transcriber =
        make_file_transcriber(settings.transcription_engine, &state.models, &settings)?;

    let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    state
        .file_transcription
        .start_batch(files, PathBuf::from(output_dir), format, transcriber)
}

/// Request cancellation of a single queued or running file by queue index.
#[tauri::command]
pub fn cancel_file_job(state: State<'_, App>, index: usize) {
    state.file_transcription.cancel_file(index);
}

/// Request cancellation of the whole batch: the running file stops and every
/// remaining queued file drains to `cancelled`.
#[tauri::command]
pub fn cancel_file_batch(state: State<'_, App>) {
    state.file_transcription.cancel_batch();
}

/// The current queue, for initial UI hydration. Live changes arrive as events.
#[tauri::command]
pub fn file_batch_status(state: State<'_, App>) -> Vec<FileJobDto> {
    state.file_transcription.status()
}
