use std::io::BufRead;
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

use super::provider::{CompletionRequest, LLMProvider};
use crate::session::Role;

pub struct OpenAIProvider;

const API_URL: &str = "https://api.openai.com/v1/chat/completions";

fn api_key() -> anyhow::Result<String> {
    std::env::var("OPENAI_API_KEY")
        .or_else(|_| {
            crate::settings::load()
                .openai_api_key
                .ok_or(std::env::VarError::NotPresent)
        })
        .context("OPENAI_API_KEY not set and not found in settings")
}

fn build_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(180))
        .build()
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

impl LLMProvider for OpenAIProvider {
    fn name(&self) -> &str {
        "openai"
    }

    fn stream_complete(
        &self,
        req: &CompletionRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> anyhow::Result<String> {
        let api_key = api_key()?;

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
            "max_tokens": 1024,
            "stream": true,
            "messages": messages,
        });

        let response = build_agent()
            .post(API_URL)
            .set("Authorization", &format!("Bearer {api_key}"))
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(|e| {
                if let ureq::Error::Status(code, resp) = e {
                    let body = resp.into_string().unwrap_or_default();
                    anyhow::anyhow!("OpenAI API error {code}: {body}")
                } else {
                    anyhow::anyhow!("OpenAI API request failed: {e}")
                }
            })?;

        let reader = std::io::BufReader::new(response.into_reader());
        let mut full = String::new();

        for line in reader.lines() {
            let line = line.context("OpenAI stream read error")?;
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
