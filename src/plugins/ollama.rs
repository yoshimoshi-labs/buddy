use std::io::BufRead;
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

use super::provider::{CompletionRequest, LLMProvider};
use crate::secrets::KeyringStore;
use crate::secrets::SecretStore;
use crate::session::Role;

pub const DEFAULT_ENDPOINT: &str = "http://localhost:11434";
pub const ENDPOINT_KEY: &str = "ollama_endpoint";

pub struct OllamaProvider {
    endpoint: String,
}

impl OllamaProvider {
    pub fn from_config() -> Self {
        let endpoint = std::env::var("OLLAMA_HOST")
            .ok()
            .or_else(|| KeyringStore.get(ENDPOINT_KEY).ok().flatten())
            .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string());
        Self { endpoint }
    }
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Deserialize)]
struct StreamChunk {
    choices: Vec<StreamChoice>,
}

impl LLMProvider for OllamaProvider {
    fn name(&self) -> &str {
        "ollama"
    }

    fn stream_complete(
        &self,
        req: &CompletionRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> anyhow::Result<String> {
        let url = format!("{}/v1/chat/completions", self.endpoint.trim_end_matches('/'));

        let messages: Vec<serde_json::Value> = req
            .turns
            .iter()
            .map(|t| {
                let role = match t.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                serde_json::json!({ "role": role, "content": t.text })
            })
            .collect();

        let body = serde_json::json!({
            "model": req.model,
            "stream": true,
            "messages": messages,
        });

        let agent = ureq::AgentBuilder::new().timeout_read(Duration::from_secs(180)).build();

        let response = agent
            .post(&url)
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(|e| {
                if let ureq::Error::Status(code, resp) = e {
                    let body = resp.into_string().unwrap_or_default();
                    anyhow::anyhow!("Ollama API error {code}: {body}")
                } else {
                    anyhow::anyhow!(
                        "Ollama request failed (is Ollama running at {}?): {e}",
                        self.endpoint
                    )
                }
            })?;

        let reader = std::io::BufReader::new(response.into_reader());
        let mut full = String::new();

        for line in reader.lines() {
            let line = line.context("Ollama stream read error")?;
            let data = match line.strip_prefix("data: ") {
                Some(d) => d,
                None => continue,
            };
            if data == "[DONE]" || data.is_empty() {
                break;
            }
            let chunk: StreamChunk = match serde_json::from_str(data) {
                Ok(c) => c,
                Err(_) => continue,
            };
            for choice in chunk.choices {
                if let Some(text) = choice.delta.content {
                    on_delta(&text);
                    full.push_str(&text);
                }
            }
        }

        Ok(full)
    }
}
