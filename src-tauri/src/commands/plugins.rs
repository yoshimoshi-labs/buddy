//! Plugin commands: list, invoke (streaming), rerun (streaming), save, delete.

use std::sync::atomic::Ordering;

use serde::Deserialize;
use tauri::State;

use buddy::plugins::PluginConfig;
use buddy::services::{App, RunRequest};
use buddy::session::{Anchor, Selection};

#[tauri::command]
pub fn get_plugins(state: State<'_, App>) -> Vec<PluginConfig> {
    state.plugins.list_enabled()
}

#[tauri::command]
pub fn get_all_plugins(state: State<'_, App>) -> Vec<PluginConfig> {
    state.plugins.list_all()
}

#[tauri::command]
pub fn save_plugin(state: State<'_, App>, plugin: PluginConfig) -> Result<(), String> {
    state.plugins.save_plugin(plugin)
}

#[tauri::command]
pub fn delete_plugin(state: State<'_, App>, plugin_id: String) -> Result<(), String> {
    state.plugins.delete_plugin(&plugin_id)
}

/// Resolved selection snapshot sent from the frontend at invocation time.
#[derive(Deserialize)]
pub struct SelectionArg {
    #[serde(default)]
    pub item_ids: Vec<String>,
    pub text: String,
}

fn parse_item_ids(ids: &[String]) -> Vec<uuid::Uuid> {
    ids.iter().filter_map(|s| s.parse::<uuid::Uuid>().ok()).collect()
}

#[tauri::command]
pub async fn invoke_plugin(
    state: State<'_, App>,
    plugin_id: String,
    selection: SelectionArg,
    anchor: Option<String>,
    custom_prompt: Option<String>,
) -> Result<(), String> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err("App is shutting down".to_string());
    }
    let req = RunRequest {
        plugin_id,
        selection: Selection {
            item_ids: parse_item_ids(&selection.item_ids),
            text: selection.text,
        },
        anchor: Anchor::from_wire(anchor.as_deref()),
        custom_prompt,
    };
    state.plugin_runner.run(req).await
}

#[tauri::command]
pub async fn rerun_plugin(state: State<'_, App>, thread_id: String) -> Result<(), String> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err("App is shutting down".to_string());
    }
    let tid = thread_id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;
    state.plugin_runner.rerun(tid).await
}
