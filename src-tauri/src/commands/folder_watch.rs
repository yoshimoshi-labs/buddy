//! Watched-folder transcription commands: thin adapters over
//! [`FolderWatchService`](buddy::services::FolderWatchService). Folder pickers
//! live in the frontend (Tauri dialog plugin); the chosen paths arrive here.
//!
//! Each watch rule pairs an input folder with a mirrored output folder; the user
//! may have any number. The watcher's activity log rides the existing
//! `session-event` stream ([`SessionEvent::WatchEntryUpdate`](buddy::session::SessionEvent),
//! tagged with `rule_id`); the only pull command is [`get_folder_watch`], for
//! initial UI hydration.

use tauri::State;

use buddy::services::App;
use buddy::session::{FolderWatchDto, WatchRuleDto};

/// The current watch rules + their recent activity, for UI hydration.
#[tauri::command]
pub fn get_folder_watch(state: State<'_, App>) -> FolderWatchDto {
    state.folder_watch.status()
}

/// Create a watch rule for `input → output` in the given `format`, starting
/// enabled. Validates both folders exist; the rule is persisted so the watcher
/// auto-resumes on the next launch. Returns the created rule.
#[tauri::command]
pub fn add_watch_rule(
    state: State<'_, App>,
    input: String,
    output: String,
    format: String,
) -> Result<WatchRuleDto, String> {
    state.folder_watch.add_rule(&state.settings, input, output, format)
}

/// Rename a rule and/or repoint its folders/format. Renaming is always allowed;
/// folder/format edits are rejected while the rule is enabled (stop it first).
#[tauri::command]
pub fn update_watch_rule(
    state: State<'_, App>,
    id: String,
    name: Option<String>,
    input: Option<String>,
    output: Option<String>,
    format: Option<String>,
) -> Result<WatchRuleDto, String> {
    state
        .folder_watch
        .update_rule(&state.settings, id, name, input, output, format)
}

/// Pause or resume a rule. Enabling re-validates its folders.
#[tauri::command]
pub fn set_watch_rule_enabled(
    state: State<'_, App>,
    id: String,
    enabled: bool,
) -> Result<WatchRuleDto, String> {
    state.folder_watch.set_rule_enabled(&state.settings, id, enabled)
}

/// Delete a rule: stop it and purge its config, processed set, and activity log.
#[tauri::command]
pub fn delete_watch_rule(state: State<'_, App>, id: String) -> Result<(), String> {
    state.folder_watch.delete_rule(&state.settings, id)
}
