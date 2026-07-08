//! Session, item, and export commands.

use tauri::State;

use buddy::services::App;
use buddy::session::{Anchor, Format, Mutation, SessionSnapshotDto};
use buddy::store::SessionMeta;

fn parse_uuid(raw: &str) -> Result<uuid::Uuid, String> {
    raw.parse::<uuid::Uuid>().map_err(|e| e.to_string())
}

// ─── get_session ────────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct GetSessionResponse {
    pub session: SessionSnapshotDto,
    pub recovered_count: usize,
}

#[tauri::command]
pub fn get_session(state: State<'_, App>) -> GetSessionResponse {
    GetSessionResponse {
        session: state.session.snapshot(),
        recovered_count: state.recovered_count,
    }
}

// ─── item mutations ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn reset_transcript(state: State<'_, App>) {
    state.session.apply(Mutation::Reset);
}

/// Note-specific because only notes are user-creatable; everything else is
/// kind-agnostic. `after`: `None` = top, `Some(id)` = after that item.
#[tauri::command]
pub fn add_note_item(state: State<'_, App>, after: Option<String>, text: Option<String>) -> String {
    let id = uuid::Uuid::new_v4();
    state.session.apply(Mutation::AddNote {
        id,
        text: text.unwrap_or_default(),
        after: Anchor::from_wire(after.as_deref()),
    });
    id.to_string()
}

#[tauri::command]
pub fn update_item(state: State<'_, App>, id: String, text: String) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state.session.apply(Mutation::EditItem { id, text });
    Ok(())
}

#[tauri::command]
pub fn delete_item(state: State<'_, App>, id: String) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state.session.apply(Mutation::DeleteItem { id });
    Ok(())
}

#[tauri::command]
pub fn move_item(state: State<'_, App>, id: String, after: Option<String>) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state
        .session
        .apply(Mutation::MoveItem { id, after: Anchor::from_wire(after.as_deref()) });
    Ok(())
}

#[tauri::command]
pub fn delete_thread(state: State<'_, App>, thread_id: String) -> Result<(), String> {
    let id = parse_uuid(&thread_id)?;
    state.session.apply(Mutation::DeleteThread { id });
    Ok(())
}

// ─── export (current session) ───────────────────────────────────────────────

#[tauri::command]
pub async fn export_transcript(state: State<'_, App>) -> Result<Option<String>, String> {
    let text = state.session.render(Format::Txt);
    if text.is_empty() {
        return Ok(None);
    }

    let handle = rfd::AsyncFileDialog::new()
        .add_filter("Text", &["txt"])
        .set_file_name("transcript.txt")
        .save_file()
        .await;

    match handle {
        None => Ok(None),
        Some(fh) => {
            std::fs::write(fh.path(), text.as_bytes()).map_err(|e| e.to_string())?;
            Ok(Some(fh.path().to_string_lossy().to_string()))
        }
    }
}

// ─── session history commands ────────────────────────────────────────────────

#[tauri::command]
pub fn list_sessions(state: State<'_, App>) -> Vec<SessionMeta> {
    state.store.list()
}

#[tauri::command]
pub fn load_session(state: State<'_, App>, id: String) -> Result<SessionSnapshotDto, String> {
    let session = state.store.load(&id).map_err(|e| e.to_string())?;
    Ok(SessionSnapshotDto::from(&session))
}

#[tauri::command]
pub fn rename_session(state: State<'_, App>, id: String, title: String) -> Result<(), String> {
    state.store.rename(&id, &title).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_session(state: State<'_, App>, id: String) -> Result<(), String> {
    state.store.delete(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_session(state: State<'_, App>, id: String) -> Result<(), String> {
    let session = state.store.load(&id).map_err(|e| e.to_string())?;
    state.session.replace(session);
    Ok(())
}

#[tauri::command]
pub async fn export_session(state: State<'_, App>, id: String) -> Result<Option<String>, String> {
    let session = state.store.load(&id).map_err(|e| e.to_string())?;
    let text = buddy::session::render(&session, Format::Txt);
    if text.is_empty() {
        return Ok(None);
    }

    let safe_title: String = session
        .title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '-' })
        .collect();
    let filename = format!("{}.txt", safe_title.trim());

    let handle = rfd::AsyncFileDialog::new()
        .add_filter("Text", &["txt"])
        .set_file_name(&filename)
        .save_file()
        .await;

    match handle {
        None => Ok(None),
        Some(fh) => {
            std::fs::write(fh.path(), text.as_bytes()).map_err(|e| e.to_string())?;
            Ok(Some(fh.path().to_string_lossy().to_string()))
        }
    }
}
