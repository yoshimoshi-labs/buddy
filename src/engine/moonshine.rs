// Stub for Phase 2: Moonshine ONNX engine via ort.
// Not implemented in Phase 1.

use super::TranscriptionEngine;

#[allow(dead_code)]
pub struct MoonshineEngine;

impl TranscriptionEngine for MoonshineEngine {
    fn transcribe(&mut self, _audio: &[f32], _sample_rate: u32) -> anyhow::Result<String> {
        Ok("(moonshine not implemented in Phase 1)".to_string())
    }
    fn name(&self) -> &str {
        "moonshine"
    }
    fn model_label(&self) -> &str {
        "moonshine-tiny"
    }
}
