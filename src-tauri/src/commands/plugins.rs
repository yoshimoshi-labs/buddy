//! Plugin commands: list, invoke (streaming), rerun (streaming), save, delete.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::Deserialize;
use tauri::State;

use buddy::plugins::{CompletionRequest, PluginConfig, ProviderFactory};
use buddy::services::App;
use buddy::session::{Anchor, LLMThread, Mutation, Selection, SessionEvent, ThreadDto, Turn};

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
    pub entry_ids: Vec<String>,
    pub text: String,
}

fn parse_entry_ids(ids: &[String]) -> Vec<uuid::Uuid> {
    ids.iter().filter_map(|s| s.parse::<uuid::Uuid>().ok()).collect()
}

/// Run a streaming completion on a blocking worker, emitting `ThreadDelta`
/// events through `session` as chunks arrive.
async fn run_streaming(
    session: Arc<buddy::services::SessionService>,
    req: CompletionRequest,
    provider_name: String,
    thread_id: uuid::Uuid,
) -> Result<String, String> {
    let thread_id_str = thread_id.to_string();
    tokio::task::spawn_blocking(move || {
        let provider =
            ProviderFactory::get(&provider_name).map_err(|e| e.to_string())?;
        let mut full = String::new();
        provider
            .stream_complete(&req, &mut |delta| {
                full.push_str(delta);
                session.emit_raw(&SessionEvent::ThreadDelta {
                    thread_id: thread_id_str.clone(),
                    delta: delta.to_string(),
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(full)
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
        state.plugins.resolve_invocation(&plugin_id, &selection.text, custom_prompt)?;

    let thread_id = uuid::Uuid::new_v4();
    let anchor_val = Anchor::from_wire(anchor.as_deref());
    let selection_val =
        Selection { entry_ids: parse_entry_ids(&selection.entry_ids), text: selection.text };

    // Emit placeholder so the frontend can show the streaming card immediately.
    let placeholder = LLMThread {
        id: thread_id,
        plugin_id: plugin_id.clone(),
        plugin_name: resolved.plugin_name.clone(),
        anchor: anchor_val.clone(),
        selection: selection_val.clone(),
        turns: vec![Turn::user(&resolved.prompt)],
        provider: resolved.provider.clone(),
        model: resolved.model.clone(),
    };
    session.emit_raw(&SessionEvent::ThreadStarted { thread: ThreadDto::from(&placeholder) });

    let req = CompletionRequest {
        model: resolved.model.clone(),
        turns: vec![Turn::user(resolved.prompt.clone())],
    };

    match run_streaming(Arc::clone(&session), req, resolved.provider.clone(), thread_id).await {
        Ok(response) => {
            let thread = LLMThread {
                id: thread_id,
                plugin_id,
                plugin_name: resolved.plugin_name,
                anchor: anchor_val,
                selection: selection_val,
                turns: vec![Turn::user(resolved.prompt), Turn::assistant(response)],
                provider: resolved.provider,
                model: resolved.model,
            };
            session.apply(Mutation::AddThread(thread));
        }
        Err(e) => {
            log::error!("invoke_plugin LLM call failed: {e}");
            session.emit_raw(&SessionEvent::ThreadError {
                thread_id: thread_id.to_string(),
                error: e.clone(),
            });
            return Err(e);
        }
    }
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

    let (prompt, model, provider_name) = state.plugins.resolve_rerun(&thread);

    // Emit thread-started so the frontend resets the streaming state.
    session.emit_raw(&SessionEvent::ThreadStarted { thread: ThreadDto::from(&thread) });

    // Pass the full turn history for multi-turn context, then append the
    // retry user turn so the LLM sees the prior exchange.
    let mut turns = thread.turns.clone();
    turns.push(Turn::user(&prompt));
    let req = CompletionRequest { model, turns };

    match run_streaming(Arc::clone(&session), req, provider_name, tid).await {
        Ok(response) => {
            session.apply(Mutation::AppendTurns {
                thread_id: tid,
                turns: vec![Turn::user(prompt), Turn::assistant(response)],
            });
        }
        Err(e) => {
            log::error!("rerun_plugin LLM call failed: {e}");
            session.emit_raw(&SessionEvent::ThreadError {
                thread_id: thread_id.clone(),
                error: e.clone(),
            });
            return Err(e);
        }
    }
    Ok(())
}
