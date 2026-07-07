use std::io::BufRead;
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

use super::provider::{CompletionRequest, LLMProvider};
use crate::session::Role;

pub struct AnthropicProvider;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";

fn api_key() -> anyhow::Result<String> {
    std::env::var("ANTHROPIC_API_KEY")
        .or_else(|_| {
            crate::settings::load()
                .anthropic_api_key
                .ok_or(std::env::VarError::NotPresent)
        })
        .context("ANTHROPIC_API_KEY not set and not found in settings")
}

fn build_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(180))
        .build()
}

/// SSE delta event from the Anthropic streaming API.
#[derive(Deserialize)]
struct SseDelta {
    #[serde(rename = "type")]
    typ: String,
    text: Option<String>,
}

#[derive(Deserialize)]
struct SseEvent {
    #[serde(rename = "type")]
    typ: String,
    delta: Option<SseDelta>,
}

impl LLMProvider for AnthropicProvider {
    fn name(&self) -> &str {
        "anthropic"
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
            .set("x-api-key", &api_key)
            .set("anthropic-version", API_VERSION)
            .set("content-type", "application/json")
            .send_json(body)
            .context("Anthropic API request failed")?;

        let reader = std::io::BufReader::new(response.into_reader());
        let mut full = String::new();

        for line in reader.lines() {
            let line = line.context("Anthropic stream read error")?;
            let data = match line.strip_prefix("data: ") {
                Some(d) => d,
                None => continue,
            };
            if data.is_empty() {
                continue;
            }
            let event: SseEvent = match serde_json::from_str(data) {
                Ok(e) => e,
                Err(_) => continue,
            };
            if event.typ == "content_block_delta" {
                if let Some(delta) = event.delta {
                    if delta.typ == "text_delta" {
                        if let Some(text) = delta.text {
                            on_delta(&text);
                            full.push_str(&text);
                        }
                    }
                }
            } else if event.typ == "message_stop" {
                break;
            }
        }

        Ok(full)
    }
}
