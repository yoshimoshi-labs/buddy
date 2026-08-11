//! Watched-folder transcription commands: thin adapters over
//! [`FolderWatchService`](buddy::services::FolderWatchService). Folder pickers
//! live in the frontend (Tauri dialog plugin); the chosen paths arrive here.
//!
//! The watcher's activity log rides the existing `session-event` stream
//! ([`SessionEvent::WatchEntryUpdate`](buddy::session::SessionEvent)); the only
//! pull command is [`get_folder_watch`], for initial UI hydration.

use tauri::State;

use buddy::services::App;
use buddy::session::FolderWatchDto;

/// The current watch configuration + recent activity, for UI hydration.
#[tauri::command]
pub fn get_folder_watch(state: State<'_, App>) -> FolderWatchDto {
    state.folder_watch.status()
}

/// Configure the watched input/output folders and export format, and enable or
/// disable the watcher. Validates that both folders exist when enabling; the
/// config is persisted so the watcher auto-resumes on the next launch.
#[tauri::command]
pub fn set_folder_watch(
    state: State<'_, App>,
    input: String,
    output: String,
    format: String,
    enabled: bool,
) -> Result<(), String> {
    state
        .folder_watch
        .set_config(&state.settings, input, output, format, enabled)
}
