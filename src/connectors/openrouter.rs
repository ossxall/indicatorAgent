use anyhow::{Context, Result, bail};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{env, time::Duration};

use super::{ChatRequest, env_string};

const DEFAULT_CHAT_ENDPOINT: &str = "https://openrouter.ai/api/v1/chat/completions";
pub(super) const DEFAULT_CHAT_MODEL: &str = "deepseek/deepseek-v4.1-flash-1214";

#[derive(Clone)]
pub(super) struct Connector {
    client: Client,
    endpoint: String,
    api_key: String,
    model: String,
    referer: String,
    title: String,
    max_output_tokens: u32,
}

impl Connector {
    pub(super) fn from_env(
        endpoint: Option<&str>,
        model: Option<&str>,
        timeout: Duration,
        default_max_output_tokens: u32,
    ) -> Result<Self> {
        let api_key = env::var("OPENROUTER_API_KEY")
            .context("set OPENROUTER_API_KEY to enable OpenRouter")?;
        if api_key.trim().is_empty() {
            bail!("OPENROUTER_API_KEY must not be empty");
        }
        let client = Client::builder()
            .timeout(timeout)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("could not create the HTTP client")?;
        let max_output_tokens = match env::var("INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS") {
            Ok(value) => value.parse::<u32>().context(
                "INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS must be a positive integer",
            )?,
            Err(env::VarError::NotPresent) => default_max_output_tokens,
            Err(error) => {
                return Err(error)
                    .context("could not read INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS");
            }
        };
        if max_output_tokens == 0 {
            bail!("INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS must be greater than zero");
        }

        Ok(Self {
            client,
            endpoint: endpoint.map(str::to_owned).unwrap_or(env_string(
                "INDICATOR_AGENT_OPENROUTER_ENDPOINT",
                DEFAULT_CHAT_ENDPOINT,
            )?),
            model: model.map(str::to_owned).unwrap_or(env_string(
                "INDICATOR_AGENT_OPENROUTER_MODEL",
                DEFAULT_CHAT_MODEL,
            )?),
            api_key,
            referer: env_string("INDICATOR_AGENT_OPENROUTER_REFERER", "http://localhost")?,
            title: env_string("INDICATOR_AGENT_OPENROUTER_TITLE", "indicatorAgent")?,
            max_output_tokens,
        })
    }

    pub(super) fn model(&self) -> &str {
        &self.model
    }

    pub(super) fn request(&self, request: &ChatRequest<'_>) -> RequestBuilder {
        self.client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .header("HTTP-Referer", &self.referer)
            .header("X-Title", &self.title)
            .json(&request_body(request, self.max_output_tokens))
    }
}

fn request_body(request: &ChatRequest<'_>, max_output_tokens: u32) -> Value {
    json!({
        "model": request.model,
        "messages": request.messages,
        "temperature": request.temperature,
        "max_tokens": request.max_tokens.min(max_output_tokens),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::ChatMessage;

    #[test]
    fn request_uses_standard_openai_fields_and_caps_output_tokens() {
        let request = ChatRequest {
            model: "deepseek/deepseek-v4.1-flash-1214",
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: "system",
                },
                ChatMessage {
                    role: "assistant",
                    content: "previous answer",
                },
                ChatMessage {
                    role: "user",
                    content: "user",
                },
            ],
            temperature: 0.1,
            max_tokens: 8192,
            reasoning_max_tokens: Some(4096),
        };
        let body = request_body(&request, 4096);

        assert_eq!(body["model"], "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["role"], "assistant");
        assert_eq!(body["messages"][1]["content"], "previous answer");
        assert_eq!(body["messages"][2]["role"], "user");
        assert!(body.get("reasoning_max_tokens").is_none());
    }
}
