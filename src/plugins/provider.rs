use crate::session::Turn;

pub struct CompletionRequest {
    pub model: String,
    /// Full conversation history; the last element must be a user turn.
    pub turns: Vec<Turn>,
}

pub trait LLMProvider: Send + Sync {
    fn name(&self) -> &str;

    /// Stream a completion, calling `on_delta` for each text chunk.
    /// Returns the fully accumulated response string on success.
    fn stream_complete(
        &self,
        req: &CompletionRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> anyhow::Result<String>;
}
