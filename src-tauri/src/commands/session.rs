//! Session, notes, and export commands.

use tauri::State;

use buddy::services::App;
use buddy::session::{Anchor, Format, Mutation, Note, SessionSnapshotDto};

fn parse_uuid(raw: &str) -> Result<uuid::Uuid, String> {
    raw.parse::<uuid::Uuid>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_session(state: State<'_, App>) -> SessionSnapshotDto {
    state.session.snapshot()
}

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
