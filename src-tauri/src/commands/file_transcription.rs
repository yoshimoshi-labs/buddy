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

use buddy::services::{
    collect_media, format_ext, make_file_transcriber, mirrored_output, App, BatchItem,
    TranscriberFactory, MEDIA_EXTS,
};
use buddy::session::{FileJobDto, Format};

/// Parse the frontend's export-format string into a [`Format`].
fn parse_format(format: &str) -> Result<Format, String> {
    match format {
        "txt" => Ok(Format::Txt),
        "md" => Ok(Format::Md),
        other => Err(format!("Unknown export format: {other}")),
    }
}

/// Lower-case the frontend's requested extensions, falling back to every
/// supported media type when the list is empty.
fn normalize_exts(extensions: &[String]) -> Vec<String> {
    if extensions.is_empty() {
        return MEDIA_EXTS.iter().map(|s| s.to_string()).collect();
    }
    extensions.iter().map(|e| e.to_ascii_lowercase()).collect()
}

/// Recursively list the transcribable media files under `folder` whose extension
/// is in `extensions` (empty = every supported type). Used by the file-upload
/// composer to show a per-folder match count before a batch is started; the walk
/// itself is repeated at [`start_file_batch`] time so a folder's current contents
/// (not a stale snapshot) are what gets transcribed.
#[tauri::command]
pub fn scan_media_folder(folder: String, extensions: Vec<String>) -> Vec<String> {
    let exts_lower = normalize_exts(&extensions);
    let exts: Vec<&str> = exts_lower.iter().map(String::as_str).collect();
    let mut found = Vec::new();
    collect_media(&PathBuf::from(folder), &exts, None, &mut found);
    found.into_iter().map(|p| p.to_string_lossy().to_string()).collect()
}

/// Append work to the transcription queue. Hand-picked `files` each land flat at
/// `output_dir/<stem>.<ext>`; each folder in `folders` is expanded recursively
/// (matching `extensions`, empty = every supported type) and its matches mirror
/// the folder's subtree under `output_dir`. Work can be added at any time —
/// including while a batch is already running; it queues behind whatever is in
/// flight and is processed `settings.max_concurrent_files` at a time (default 1).
/// Fails if live recording is active (§8 mutual exclusion) or nothing matched.
#[tauri::command]
pub fn start_file_batch(
    state: State<'_, App>,
    files: Vec<String>,
    folders: Vec<String>,
    output_dir: String,
    format: String,
    extensions: Vec<String>,
) -> Result<Vec<FileJobDto>, String> {
    if state.recording.is_recording() {
        return Err("Stop the live recording before transcribing files".to_string());
    }
    let format = parse_format(&format)?;
    let output_dir = PathBuf::from(output_dir);
    let ext = format_ext(format);

    let exts_lower = normalize_exts(&extensions);
    let exts: Vec<&str> = exts_lower.iter().map(String::as_str).collect();

    let mut items: Vec<BatchItem> = Vec::new();

    // Hand-picked files land flat at the output root.
    for f in files {
        let input = PathBuf::from(f);
        let stem = input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "transcript".to_string());
        let output = output_dir.join(format!("{stem}.{ext}"));
        items.push(BatchItem { input, output });
    }

    // Each folder is expanded recursively; matches mirror the folder's subtree
    // under `output_dir`. Skip the output tree so re-runs don't feed transcripts
    // back in when someone points output inside the scanned folder.
    for folder in folders {
        let root = PathBuf::from(folder);
        let mut found = Vec::new();
        collect_media(&root, &exts, Some(&output_dir), &mut found);
        for file in found {
            let output = mirrored_output(&root, &output_dir, &file, ext);
            items.push(BatchItem { input: file, output });
        }
    }

    if items.is_empty() {
        return Err("No transcribable audio files were found.".to_string());
    }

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

    state
        .file_transcription
        .start_batch(items, format, max_concurrent, factory)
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
