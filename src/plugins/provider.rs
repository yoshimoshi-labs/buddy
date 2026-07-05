pub trait LLMProvider: Send + Sync {
    fn name(&self) -> &str;
    fn complete(&self, prompt: &str, model: &str) -> anyhow::Result<String>;
}
