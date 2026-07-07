//! Plugin commands: list, invoke, and rerun. The LLM call runs on a blocking
//! worker; resolution and thread bookkeeping live in `PluginService` /
//! `SessionService`.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::Deserialize;
use tauri::State;

use buddy::plugins::{PluginConfig, ProviderFactory};
use buddy::services::App;
use buddy::session::{Anchor, LLMThread, Mutation, Selection, Turn};

#[tauri::command]
pub fn get_plugins(state: State<'_, App>) -> Vec<PluginConfig> {
    state.plugins.list_enabled()
}

#[tauri::command]
pub fn get_all_plugins(state: State<'_, App>) -> Vec<PluginConfig> {
    state.plugins.list_all()
}

/// Resolved selection snapshot sent from the frontend at invocation time.
#[derive(Deserialize)]
pub struct SelectionArg {
    #[serde(default)]
    pub entry_ids: Vec<String>,
    pub text: String,
}

fn parse_entry_ids(ids: &[String]) -> Vec<uuid::Uuid> {
    ids.iter().filter_map(|s| s.parse::<uuid::Uuid>().ok()).collect()
}

/// Run one non-streaming completion on a blocking worker.
async fn run_completion(prompt: String, model: String, provider: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        ProviderFactory::get(&provider)
            .map_err(|e| e.to_string())?
            .complete(&prompt, &model)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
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
    let session = Arc::clone(&state.session);
    let resolved =
        state
            .plugins
            .resolve_invocation(&plugin_id, &selection.text, custom_prompt)?;

    let response =
        run_completion(resolved.prompt.clone(), resolved.model.clone(), resolved.provider.clone())
            .await
            .map_err(|e| {
                log::error!("invoke_plugin LLM call failed: {e}");
                e
            })?;

    let thread = LLMThread {
        id: uuid::Uuid::new_v4(),
        plugin_id,
        plugin_name: resolved.plugin_name,
        anchor: Anchor::from_wire(anchor.as_deref()),
        selection: Selection {
            entry_ids: parse_entry_ids(&selection.entry_ids),
            text: selection.text,
        },
        turns: vec![Turn::user(resolved.prompt), Turn::assistant(response)],
        provider: resolved.provider,
        model: resolved.model,
    };

    session.apply(Mutation::AddThread(thread));
    Ok(())
}

#[tauri::command]
pub async fn rerun_plugin(state: State<'_, App>, thread_id: String) -> Result<(), String> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err("App is shutting down".to_string());
    }
    let tid = thread_id.parse::<uuid::Uuid>().map_err(|e| e.to_string())?;
    let session = Arc::clone(&state.session);

    let thread = session
        .with_session(|s| s.threads.iter().find(|t| t.id == tid).cloned())
        .ok_or_else(|| format!("Thread not found: {thread_id}"))?;
    let (prompt, model, provider) = state.plugins.resolve_rerun(&thread);

    let response = run_completion(prompt.clone(), model.clone(), provider)
        .await
        .map_err(|e| {
            log::error!("rerun_plugin LLM call failed: {e}");
            e
        })?;

    session.apply(Mutation::AppendTurns {
        thread_id: tid,
        turns: vec![Turn::user(prompt), Turn::assistant(response)],
    });
    Ok(())
}
