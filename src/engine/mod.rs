pub mod moonshine;
pub mod whisper;

pub trait TranscriptionEngine: Send {
    fn transcribe(&mut self, audio: &[f32], sample_rate: u32) -> anyhow::Result<String>;
    #[allow(dead_code)]
    fn name(&self) -> &str;
    #[allow(dead_code)]
    fn model_label(&self) -> &str;
}
