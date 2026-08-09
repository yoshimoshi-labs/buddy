use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::TranscriptionEngine;

pub struct WhisperEngine {
    ctx: WhisperContext,
    model_label: String,
    language: String,
    no_speech_thold: f32,
}

/// Raw ggml abort callback. `user_data` points at the shared cancel [`AtomicBool`];
/// returning `true` tells whisper to abort the in-flight inference.
///
/// We wire this by hand instead of `FullParams::set_abort_callback_safe` because that
/// method is unsound in whisper-rs 0.16.0: its trampoline is instantiated with the
/// concrete closure type `F` while the user-data it stores is a `Box<dyn FnMut() -> bool>`,
/// so it reinterprets the pointer as the wrong type and calls into garbage memory (the
/// symptom is a "generic whisper error" with a code that varies run to run). This
/// hand-rolled version reads the flag the caller actually stored.
unsafe extern "C" fn abort_trampoline(user_data: *mut std::ffi::c_void) -> bool {
    if user_data.is_null() {
        return false;
    }
    (*(user_data as *const AtomicBool)).load(Ordering::Relaxed)
}

impl WhisperEngine {
    pub fn load(model_path: &std::path::Path, model_label: impl Into<String>) -> Result<Self> {
        let ctx = WhisperContext::new_with_params(
            model_path.to_str().ok_or_else(|| anyhow::anyhow!("invalid path"))?,
            WhisperContextParameters::default(),
        )
        .map_err(|e| anyhow::anyhow!("Failed to load Whisper model: {e:?}"))?;
        Ok(Self {
            ctx,
            model_label: model_label.into(),
            language: "en".to_string(),
            no_speech_thold: 0.6,
        })
    }

    /// Shared inference core. When `cancel` is `Some`, an abort callback checks it
    /// so the C-level inference bails out mid-utterance once it flips to `true`.
    fn run(&mut self, audio: &[f32], cancel: Option<Arc<AtomicBool>>) -> Result<String> {
        let mut state = self.ctx.create_state()?;
        let mut params = FullParams::new(SamplingStrategy::BeamSearch { beam_size: 5, patience: 1.0 });
        params.set_n_threads(4);
        let lang = if self.language == "auto" { None } else { Some(self.language.as_str()) };
        params.set_language(lang);
        params.set_no_speech_thold(self.no_speech_thold);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if let Some(cancel) = &cancel {
            // `cancel` (an owned local) outlives the synchronous `full` call below, so
            // the pointer into its `AtomicBool` stays valid for as long as the callback
            // can fire. Nothing is leaked — no heap closure is involved.
            unsafe {
                params.set_abort_callback(Some(abort_trampoline));
                params.set_abort_callback_user_data(Arc::as_ptr(cancel) as *mut std::ffi::c_void);
            }
        }

        state.full(params, audio)?;
        // Keep `cancel` alive until the callback can no longer fire.
        drop(cancel);

        let n = state.full_n_segments();
        let mut text = String::new();
        for i in 0..n {
            if let Some(seg) = state.get_segment(i) {
                if let Ok(s) = seg.to_str() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(s.trim());
                }
            }
        }
        Ok(text)
    }
}

impl TranscriptionEngine for WhisperEngine {
    fn apply_pipeline_config(&mut self, language: &str, no_speech_thold: f32) {
        self.language = language.to_string();
        self.no_speech_thold = no_speech_thold;
    }

    fn transcribe(&mut self, audio: &[f32], _sample_rate: u32) -> Result<String> {
        self.run(audio, None)
    }

    fn transcribe_cancellable(
        &mut self,
        audio: &[f32],
        _sample_rate: u32,
        cancel: &Arc<AtomicBool>,
    ) -> Result<String> {
        self.run(audio, Some(Arc::clone(cancel)))
    }

    fn name(&self) -> &str {
        "whisper"
    }

    fn model_label(&self) -> &str {
        &self.model_label
    }
}

pub fn resolve_whisper_model_from_repo(repo: &str, file: &str) -> Result<std::path::PathBuf> {
    use hf_hub::api::sync::Api;
    let api = Api::new()?;
    let hf_repo = api.model(repo.to_string());
    let path = hf_repo.get(file)?;
    Ok(path)
}

/// Stub engine returned when the model isn't downloaded yet.
pub struct StubEngine;

impl TranscriptionEngine for StubEngine {
    fn transcribe(&mut self, _audio: &[f32], _sample_rate: u32) -> Result<String> {
        Ok("(model not ready — download in progress)".to_string())
    }
    fn name(&self) -> &str {
        "stub"
    }
    fn model_label(&self) -> &str {
        "stub"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioSource, ChunkPass, UtteranceChunk};
    use crate::transcript::{EntryState, Speaker, TranscriptEntry};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    struct FakeEngine {
        response: String,
    }

    impl TranscriptionEngine for FakeEngine {
        fn transcribe(&mut self, _audio: &[f32], _sample_rate: u32) -> Result<String> {
            Ok(self.response.clone())
        }
        fn name(&self) -> &str {
            "fake"
        }
        fn model_label(&self) -> &str {
            "fake-v1"
        }
    }

    #[test]
    fn engine_is_trait_object() {
        let _engine: Box<dyn TranscriptionEngine> = Box::new(FakeEngine {
            response: "ok".into(),
        });
    }

    #[test]
    fn default_transcribe_cancellable_delegates_to_transcribe() {
        // FakeEngine does not override `transcribe_cancellable`, so the default
        // must behave exactly like `transcribe` and ignore the cancel flag.
        let mut engine = FakeEngine { response: "delegated".into() };
        let cancel = Arc::new(AtomicBool::new(true)); // set — still ignored by default
        let out = engine
            .transcribe_cancellable(&[0.0; 8], 16_000, &cancel)
            .unwrap();
        assert_eq!(out, "delegated");
    }

    #[test]
    fn confirmed_chunk_yields_transcript_entry() {
        let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<UtteranceChunk>();
        let (entry_tx, entry_rx) = std::sync::mpsc::channel::<TranscriptEntry>();

        let engine: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(FakeEngine {
                response: "hello world".into(),
            })));

        let engine_clone = Arc::clone(&engine);
        std::thread::spawn(move || {
            for chunk in chunk_rx {
                if chunk.pass != ChunkPass::Confirmed {
                    continue;
                }
                let speaker = match chunk.source {
                    AudioSource::Mic => Speaker::You,
                    AudioSource::System => Speaker::Them,
                };
                let text = engine_clone
                    .lock()
                    .unwrap()
                    .transcribe(&chunk.samples, 16_000)
                    .unwrap();
                let _ = entry_tx.send(TranscriptEntry {
                    utterance_id: chunk.utterance_id,
                    speaker,
                    text,
                    state: EntryState::Confirmed,
                    timestamp: std::time::SystemTime::now(),
                    source_offset_ms: None,
                });
            }
        });

        let id = Uuid::new_v4();
        chunk_tx
            .send(UtteranceChunk {
                utterance_id: id,
                source: AudioSource::Mic,
                samples: vec![0.0; 100],
                pass: ChunkPass::Confirmed,
                start_sample: None,
            })
            .unwrap();

        let entry = entry_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(entry.utterance_id, id);
        assert_eq!(entry.speaker, Speaker::You);
        assert_eq!(entry.state, EntryState::Confirmed);
        assert_eq!(entry.text, "hello world");
    }

    #[test]
    fn mic_source_maps_to_speaker_you() {
        let speaker = match AudioSource::Mic {
            AudioSource::Mic => Speaker::You,
            AudioSource::System => Speaker::Them,
        };
        assert_eq!(speaker, Speaker::You);
    }
}
