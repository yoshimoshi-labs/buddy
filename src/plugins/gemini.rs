use anyhow::Context;
use serde::Deserialize;

use super::provider::LLMProvider;

pub struct GeminiProvider;

const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";

#[derive(Deserialize)]
struct Part {
    text: String,
}

#[derive(Deserialize)]
struct Content {
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Candidate {
    content: Content,
}

#[derive(Deserialize)]
struct GenerateContentResponse {
    candidates: Vec<Candidate>,
}

impl LLMProvider for GeminiProvider {
    fn name(&self) -> &str {
        "gemini"
    }

    fn complete(&self, prompt: &str, model: &str) -> anyhow::Result<String> {
        let api_key = std::env::var("GOOGLE_GEMINI_API_KEY")
            .or_else(|_| {
                let settings = crate::settings::load();
                settings
                    .google_gemini_api_key
                    .ok_or(std::env::VarError::NotPresent)
            })
            .context("GOOGLE_GEMINI_API_KEY not set and not found in settings")?;

        let url = format!("{API_BASE}/{model}:generateContent?key={api_key}");

        let body = serde_json::json!({
            "contents": [{ "parts": [{ "text": prompt }] }]
        });

        let http_response = ureq::post(&url)
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(|e| {
                // ureq v2 wraps non-2xx in ureq::Error::Status; extract the body for context
                if let ureq::Error::Status(code, resp) = e {
                    let body = resp.into_string().unwrap_or_default();
                    anyhow::anyhow!("Gemini API error {code}: {body}")
                } else {
                    anyhow::anyhow!("Gemini API request failed: {e}")
                }
            })?;

        let response: GenerateContentResponse = http_response
            .into_json()
            .context("Failed to parse Gemini API response")?;

        response
            .candidates
            .into_iter()
            .next()
            .and_then(|c| c.content.parts.into_iter().next())
            .map(|p| p.text)
            .ok_or_else(|| anyhow::anyhow!("Gemini returned empty candidates"))
    }
}
