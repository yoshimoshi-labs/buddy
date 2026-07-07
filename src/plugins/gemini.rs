use std::io::BufRead;
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

use super::provider::{CompletionRequest, LLMProvider};
use crate::session::Role;

pub struct GeminiProvider;

const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";

fn api_key() -> anyhow::Result<String> {
    std::env::var("GOOGLE_GEMINI_API_KEY")
        .or_else(|_| {
            crate::settings::load()
                .google_gemini_api_key
                .ok_or(std::env::VarError::NotPresent)
        })
        .context("GOOGLE_GEMINI_API_KEY not set and not found in settings")
}

fn build_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(180))
        .build()
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
}

#[derive(Deserialize)]
struct Content {
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Candidate {
    content: Option<Content>,
}

#[derive(Deserialize)]
struct StreamResponse {
    candidates: Option<Vec<Candidate>>,
}

impl LLMProvider for GeminiProvider {
    fn name(&self) -> &str {
        "gemini"
    }

    fn stream_complete(
        &self,
        req: &CompletionRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> anyhow::Result<String> {
        let api_key = api_key()?;

        // Gemini uses "user" / "model" roles; map from session roles.
        let contents: Vec<serde_json::Value> = req
            .turns
            .iter()
            .map(|t| {
                let role = match t.role {
                    Role::User => "user",
                    Role::Assistant => "model",
                };
                serde_json::json!({
                    "role": role,
                    "parts": [{ "text": t.text }]
                })
            })
            .collect();

        let body = serde_json::json!({ "contents": contents });

        let url = format!("{API_BASE}/{}:streamGenerateContent?key={api_key}&alt=sse", req.model);

        let response = build_agent()
            .post(&url)
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(|e| {
                if let ureq::Error::Status(code, resp) = e {
                    let body = resp.into_string().unwrap_or_default();
                    anyhow::anyhow!("Gemini API error {code}: {body}")
                } else {
                    anyhow::anyhow!("Gemini API request failed: {e}")
                }
            })?;

        let reader = std::io::BufReader::new(response.into_reader());
        let mut full = String::new();

        for line in reader.lines() {
            let line = line.context("Gemini stream read error")?;
            let data = match line.strip_prefix("data: ") {
                Some(d) => d,
                None => continue,
            };
            if data.is_empty() {
                continue;
            }
            let chunk: StreamResponse = match serde_json::from_str(data) {
                Ok(c) => c,
                Err(_) => continue,
            };
            if let Some(candidates) = chunk.candidates {
                for candidate in candidates {
                    if let Some(content) = candidate.content {
                        for part in content.parts {
                            if let Some(text) = part.text {
                                on_delta(&text);
                                full.push_str(&text);
                            }
                        }
                    }
                }
            }
        }

        Ok(full)
    }
}
