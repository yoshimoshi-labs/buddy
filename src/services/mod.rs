//! The service layer: the backend's owned state, decomposed into focused
//! services instead of one god mutex.
//!
//! Each service owns its own locks and threads and emits typed events through
//! an [`EventSink`]. [`App`] is just a bag of service handles — the value the
//! Tauri layer manages. Because the cpal stream now lives on a thread owned by
//! [`RecordingService`] (never inside `App`), `App` is genuinely `Send + Sync`
//! with no `unsafe`.

pub mod file_transcription;
pub mod folder_watch;
pub mod live_transcription;
pub mod models;
pub mod plugin_runner;
pub mod plugins;
pub mod recording;
pub mod session;
pub mod settings;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::session::SessionEvent;
use crate::store::SessionStore;

pub use file_transcription::{
    collect_media, format_ext, make_file_transcriber, mirrored_output, AppleFileTranscriber,
    BatchItem, FileStage, FileTranscriptionService, TranscriberFactory, WhisperFileTranscriber,
    MEDIA_EXTS,
};
pub use folder_watch::FolderWatchService;
pub use live_transcription::{
    make_live_transcriber, AppleLiveTranscriber, LiveTranscriber, WhisperLiveTranscriber,
};
pub use models::{ModelService, ModelStateEntry, ModelUiState};
pub use plugin_runner::{PluginRunner, RunRequest};
pub use plugins::PluginService;
pub use recording::RecordingService;
pub use session::SessionService;
pub use settings::SettingsService;

/// The one channel services push backend→frontend events through. Kept
/// abstract so services stay free of Tauri and can be unit-tested with a fake.
pub trait EventSink: Send + Sync + 'static {
    /// Emit a named event with a JSON payload.
    fn emit_json(&self, event: &str, payload: serde_json::Value);

    /// Emit onto the single `session-event` stream.
    fn emit_session(&self, event: &SessionEvent) {
        self.emit_json(
            "session-event",
            serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
        );
    }
}

/// The bag of service handles. Replaces `Arc<Mutex<AppState>>`.
pub struct App {
    pub session: Arc<SessionService>,
    pub recording: RecordingService,
    pub models: Arc<ModelService>,
    pub plugins: Arc<PluginService>,
    pub plugin_runner: PluginRunner,
    pub settings: Arc<SettingsService>,
    pub file_transcription: Arc<FileTranscriptionService>,
    pub folder_watch: Arc<FolderWatchService>,
    pub store: Arc<SessionStore>,
    /// Number of sessions recovered from crashed journals on startup.
    pub recovered_count: usize,
    /// Set once at window close so in-flight async work bails out cleanly.
    pub shutting_down: Arc<AtomicBool>,
}

impl App {
    pub fn new(sink: Arc<dyn EventSink>) -> Self {
        let settings = Arc::new(SettingsService::new());
        let store = Arc::new(SessionStore::new());
        let recovered_count = store.compact_crashed();
        let session = Arc::new(SessionService::new(Arc::clone(&sink), Arc::clone(&store)));
        let models = Arc::new(ModelService::new(Arc::clone(&settings), Arc::clone(&sink)));
        let recording = RecordingService::new(Arc::clone(&session));
        let plugins = Arc::new(PluginService::new(Arc::clone(&settings)));
        let plugin_runner = PluginRunner::new(Arc::clone(&plugins), Arc::clone(&session));
        let file_transcription = Arc::new(FileTranscriptionService::new(
            Arc::clone(&store),
            Arc::clone(&sink),
        ));
        // The watcher polls the recording flag + batch-active flag to defer its own
        // heavy transcription while either holds the engine; it auto-resumes now if
        // the persisted config had it enabled.
        let folder_watch = FolderWatchService::new(
            Arc::clone(&store),
            Arc::clone(&sink),
            Arc::clone(&models),
            Arc::clone(&settings),
            recording.active_flag(),
            Arc::clone(&file_transcription),
        );

        Self {
            session,
            recording,
            models,
            plugins,
            plugin_runner,
            settings,
            file_transcription,
            folder_watch,
            store,
            recovered_count,
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }
}
