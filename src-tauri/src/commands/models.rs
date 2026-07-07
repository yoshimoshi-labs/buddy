//! Model registry commands: list, download, delete, swap, and custom models.

use tauri::State;

use buddy::models::ModelId;
use buddy::services::{App, ModelStateEntry};
use buddy::settings::CustomWhisperConfig;

#[tauri::command]
pub fn get_model_states(state: State<'_, App>) -> Vec<ModelStateEntry> {
    state.models.list()
}

#[tauri::command]
pub fn download_model(state: State<'_, App>, model_id: ModelId) -> Result<(), String> {
    state.models.download(model_id)
}

#[tauri::command]
pub fn delete_model(state: State<'_, App>, model_id: ModelId) -> Result<(), String> {
    state.models.delete(model_id)
}

#[tauri::command]
pub fn swap_engine(state: State<'_, App>, model_id: ModelId) -> Result<(), String> {
    state.models.swap(model_id)
}

#[tauri::command]
pub fn swap_preview_engine(state: State<'_, App>, model_id: ModelId) -> Result<(), String> {
    state.models.swap_preview(model_id)
}

#[tauri::command]
pub fn save_custom_whisper(
    state: State<'_, App>,
    repo: String,
    file: String,
    label: String,
    params: Option<String>,
    size_hint: Option<String>,
) -> Result<(), String> {
    state
        .models
        .save_custom(CustomWhisperConfig { repo, file, label, params, size_hint })
}

#[tauri::command]
pub fn remove_custom_whisper(state: State<'_, App>, model_id: ModelId) -> Result<(), String> {
    state.models.remove_custom(model_id)
}
