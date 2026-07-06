use anyhow::Context;
use serde::Deserialize;

use super::provider::LLMProvider;

pub struct OpenAIProvider;

const API_URL: &str = "https://api.openai.com/v1/chat/completions";

#[derive(Deserialize)]
struct MessageContent {
    content: String,
}

#[derive(Deserialize)]
struct Choice {
    message: MessageContent,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<Choice>,
}

impl LLMProvider for OpenAIProvider {
    fn name(&self) -> &str {
        "openai"
    }

    fn complete(&self, prompt: &str, model: &str) -> anyhow::Result<String> {
        let api_key = std::env::var("OPENAI_API_KEY")
            .or_else(|_| {
                let settings = crate::settings::load();
                settings
                    .openai_api_key
                    .ok_or(std::env::VarError::NotPresent)
            })
            .context("OPENAI_API_KEY not set and not found in settings")?;

        let body = serde_json::json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [{ "role": "user", "content": prompt }]
        });

        let http_response = ureq::post(API_URL)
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

        let response: ChatCompletionResponse = http_response
            .into_json()
            .context("Failed to parse OpenAI API response")?;

        response
            .choices
            .into_iter()
            .next()
            .map(|c| c.message.content)
            .ok_or_else(|| anyhow::anyhow!("OpenAI returned empty choices"))
    }
}
