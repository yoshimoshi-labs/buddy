use anyhow::Context;
use serde::Deserialize;

use super::provider::LLMProvider;

pub struct AnthropicProvider;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";

#[derive(Deserialize)]
struct ContentBlock {
    text: String,
}

#[derive(Deserialize)]
struct MessagesResponse {
    content: Vec<ContentBlock>,
}

impl LLMProvider for AnthropicProvider {
    fn name(&self) -> &str {
        "anthropic"
    }

    fn complete(&self, prompt: &str, model: &str) -> anyhow::Result<String> {
        let api_key = std::env::var("ANTHROPIC_API_KEY")
            .or_else(|_| {
                let settings = crate::settings::load();
                settings
                    .anthropic_api_key
                    .ok_or_else(|| std::env::VarError::NotPresent)
            })
            .context("ANTHROPIC_API_KEY not set and not found in settings")?;

        let body = serde_json::json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [{ "role": "user", "content": prompt }]
        });

        let response: MessagesResponse = ureq::post(API_URL)
            .set("x-api-key", &api_key)
            .set("anthropic-version", API_VERSION)
            .set("content-type", "application/json")
            .send_json(body)
            .context("Anthropic API request failed")?
            .into_json()
            .context("Failed to parse Anthropic API response")?;

        response
            .content
            .into_iter()
            .next()
            .map(|b| b.text)
            .ok_or_else(|| anyhow::anyhow!("Anthropic returned empty content"))
    }
}
