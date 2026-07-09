pub mod moonshine;
pub mod whisper;

use crate::models::{ModelFamily, ModelSpec};

pub trait TranscriptionEngine: Send {
    fn transcribe(&mut self, audio: &[f32], sample_rate: u32) -> anyhow::Result<String>;
    #[allow(dead_code)]
    fn name(&self) -> &str;
    #[allow(dead_code)]
    fn model_label(&self) -> &str;
    fn apply_pipeline_config(&mut self, _language: &str, _no_speech_thold: f32) {}
}

/// The one place a `ModelSpec` becomes a running engine. Resolves the model
/// files from the hf-hub cache (downloading if absent) and loads them.
/// Blocking — call from a background thread.
pub fn load(spec: &ModelSpec) -> anyhow::Result<Box<dyn TranscriptionEngine>> {
    match spec.family {
        ModelFamily::Whisper => {
            let file = spec
                .files
                .first()
                .ok_or_else(|| anyhow::anyhow!("{}: spec has no files", spec.id))?;
            let path = whisper::resolve_whisper_model_from_repo(&spec.repo, file)?;
            Ok(Box::new(whisper::WhisperEngine::load(&path, spec.display.clone())?))
        }
        ModelFamily::Moonshine => {
            // Moonshine files live at onnx/{size}/*.onnx — the size is the loader arg.
            let size = spec
                .files
                .first()
                .and_then(|f| f.split('/').nth(1))
                .ok_or_else(|| anyhow::anyhow!("{}: cannot derive moonshine size", spec.id))?;
            let m = moonshine::resolve_moonshine_models(size)?;
            Ok(Box::new(moonshine::MoonshineEngine::load(&m, spec.id.as_str())?))
        }
    }
}
