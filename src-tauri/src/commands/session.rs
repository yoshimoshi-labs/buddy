//! Session, notes, and export commands.

use tauri::State;

use buddy::services::App;
use buddy::session::{Anchor, Format, Mutation, Note, SessionSnapshotDto};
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

// ─── transcript mutations ───────────────────────────────────────────────────

#[tauri::command]
pub fn reset_transcript(state: State<'_, App>) {
    state.session.apply(Mutation::Reset);
}

#[tauri::command]
pub fn edit_entry(state: State<'_, App>, utterance_id: String, text: String) -> Result<(), String> {
    let id = parse_uuid(&utterance_id)?;
    state.session.apply(Mutation::EditEntry { id, text });
    Ok(())
}

// ─── notes ──────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn add_note(state: State<'_, App>, anchor: Option<String>, text: Option<String>) -> String {
    let id = uuid::Uuid::new_v4();
    let note = Note {
        id,
        text: text.unwrap_or_default(),
        anchor: Anchor::from_wire(anchor.as_deref()),
    };
    state.session.apply(Mutation::AddNote(note));
    id.to_string()
}

#[tauri::command]
pub fn update_note(state: State<'_, App>, id: String, text: String) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state.session.apply(Mutation::UpdateNote { id, text });
    Ok(())
}

#[tauri::command]
pub fn delete_note(state: State<'_, App>, id: String) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state.session.apply(Mutation::DeleteNote { id });
    Ok(())
}

#[tauri::command]
pub fn move_note(state: State<'_, App>, id: String, anchor: Option<String>) -> Result<(), String> {
    let id = parse_uuid(&id)?;
    state
        .session
        .apply(Mutation::MoveNote { id, anchor: Anchor::from_wire(anchor.as_deref()) });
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
