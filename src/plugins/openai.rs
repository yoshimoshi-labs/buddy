use super::provider::LLMProvider;

pub struct OpenAIProvider;

impl LLMProvider for OpenAIProvider {
    fn name(&self) -> &str {
        "openai"
    }

    fn complete(&self, _prompt: &str, _model: &str) -> anyhow::Result<String> {
        Err(anyhow::anyhow!("OpenAI provider not yet implemented"))
    }
}
