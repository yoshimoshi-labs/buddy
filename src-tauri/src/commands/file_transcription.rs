//! Offline (file-upload) transcription commands: thin adapters over
//! [`FileTranscriptionService`]. Native file/folder pickers live in the
//! frontend (Tauri dialog plugin); the paths arrive here already chosen, so the
//! Rust side never opens a dialog.
//!
//! Progress and status ride the existing `session-event` stream
//! ([`SessionEvent::FileJobUpdate`] / [`SessionEvent::FileBatchDone`]); the only
//! pull command is [`file_batch_status`], for initial UI hydration.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;

use buddy::services::{make_file_transcriber, App, TranscriberFactory};
use buddy::session::{FileJobDto, Format};

/// Parse the frontend's export-format string into a [`Format`].
fn parse_format(format: &str) -> Result<Format, String> {
    match format {
        "txt" => Ok(Format::Txt),
        "md" => Ok(Format::Md),
        other => Err(format!("Unknown export format: {other}")),
    }
}

/// Append `files` to the transcription queue, writing each result to
/// `output_dir/<stem>.<ext>`. Files can be added at any time — including while a
/// batch is already running; they queue behind whatever is in flight and are
/// processed `settings.max_concurrent_files` at a time (default 1). Fails only if
/// live recording is active (§8 mutual exclusion).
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

    let settings = state.settings.get();
    let max_concurrent = settings.max_concurrent_files;
    let engine_choice = settings.transcription_engine;

    // Each pool worker builds its own transcriber from this factory. For Whisper
    // that lazily loads the confirmed model (owned by the worker, freed when it
    // retires); for Apple it resolves the native helper — which never touches
    // ModelService. Cloning the `Arc<ModelService>` and owning `settings` keeps
    // the closure `'static` so it can run on a worker thread.
    let models = Arc::clone(&state.models);
    let factory: TranscriberFactory =
        Arc::new(move || make_file_transcriber(engine_choice, &models, &settings));

    let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    state.file_transcription.start_batch(
        files,
        PathBuf::from(output_dir),
        format,
        max_concurrent,
        factory,
    )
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

/// Drop terminal rows from the queue so the tray starts fresh. A no-op while a
/// batch is still running.
#[tauri::command]
pub fn clear_file_jobs(state: State<'_, App>) {
    state.file_transcription.clear();
}
