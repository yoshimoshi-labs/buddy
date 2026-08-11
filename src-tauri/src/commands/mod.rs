//! Tauri command layer: thin adapters only.
//!
//! Each command parses its args, calls one (or a few) service methods on the
//! managed [`App`](buddy::services::App), and maps the error. No logic, no I/O,
//! no locks live here — those belong to the services.

pub mod file_transcription;
pub mod folder_watch;
pub mod models;
pub mod plugins;
pub mod recording;
pub mod session;
pub mod system;

pub use file_transcription::*;
pub use folder_watch::*;
pub use models::*;
pub use plugins::*;
pub use recording::*;
pub use session::*;
pub use system::*;
