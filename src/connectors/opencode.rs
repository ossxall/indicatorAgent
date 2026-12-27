use crate::config::MemoryConfig;
use anyhow::{Context, Result, bail};
use reqwest::{Client, RequestBuilder};
use serde::Serialize;
use std::{env, time::Duration};

use super::{ChatRequest, env_string};

const DEFAULT_CHAT_ENDPOINT: &str = "https://opencode.ai/inference/openai/v1/chat/completions";
pub(super) const DEFAULT_CHAT_MODEL: &str = "deepseek-v4.1-flash";
const DEFAULT_EMBEDDING_ENDPOINT: &str = "https://opencode.ai/inference/openai/v1/embeddings";
const DEFAULT_EMBEDDING_MODEL: &str = "qwen3-embedding-8b";
const MAX_EMBEDDING_INPUTS: usize = 64;
const MAX_EMBEDDING_INPUT_BYTES: usize = 16_384;
const MAX_EMBEDDING_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
struct StreamingChatRequest<'a> {
    #[serde(flatten)]
    request: &'a ChatRequest<'a>,
    stream: bool,
}

#[derive(Clone)]
pub(super) struct Connector {
    client: Client,
    endpoint: String,
    api_key: String,
    model: String,
}

impl Connector {
    pub(super) fn from_env(
        endpoint: Option<&str>,
        model: Option<&str>,
        timeout: Duration,
    ) -> Result<Self> {
        let api_key =
            env::var("OPENCODE_API_KEY").context("set OPENCODE_API_KEY to enable OpenCode")?;
        if api_key.trim().is_empty() {
            bail!("OPENCODE_API_KEY must not be empty");
        }

        Ok(Self {
            client: build_http_client(timeout)?,
            endpoint: endpoint.map(str::to_owned).unwrap_or(env_string(
                "INDICATOR_AGENT_OPENCODE_ENDPOINT",
                DEFAULT_CHAT_ENDPOINT,
            )?),
            model: model.map(str::to_owned).unwrap_or(env_string(
                "INDICATOR_AGENT_OPENCODE_MODEL",
                DEFAULT_CHAT_MODEL,
            )?),
            api_key,
        })
    }

    pub(super) fn model(&self) -> &str {
        &self.model
    }

    pub(super) fn request(&self, request: &ChatRequest<'_>) -> RequestBuilder {
        self.client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(&StreamingChatRequest {
                request,
                stream: true,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::ChatMessage;

    #[test]
    fn chat_request_enables_sse_streaming() {
        let request = ChatRequest {
            model: "deepseek-v4.1-flash",
            messages: vec![ChatMessage {
                role: "user",
                content: "write a spec",
            }],
            temperature: 0.1,
            max_tokens: 8192,
            reasoning_max_tokens: Some(4096),
        };
        let body = serde_json::to_value(StreamingChatRequest {
            request: &request,
            stream: true,
        })
        .unwrap();

        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "deepseek-v4.1-flash");
        assert_eq!(body["messages"][0]["content"], "write a spec");
        assert_eq!(body["reasoning_max_tokens"], 4096);
    }
}

#[derive(Clone)]
pub(crate) struct EmbeddingClient {
    client: Client,
    endpoint: String,
    api_key: String,
    model: String,
    model_revision: String,
    dimensions: usize,
}

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a [String],
    encoding_format: &'static str,
}

impl EmbeddingClient {
    pub(crate) fn from_env(config: &MemoryConfig) -> Result<Self> {
        let api_key = env::var("OPENCODE_API_KEY")
            .context("set OPENCODE_API_KEY to enable knowledge embeddings")?;
        if api_key.trim().is_empty() {
            bail!("OPENCODE_API_KEY must not be empty");
        }
        Self::new(config.clone(), api_key)
    }

    pub(crate) fn new(config: MemoryConfig, api_key: String) -> Result<Self> {
        let endpoint = if config.embedding_endpoint == DEFAULT_EMBEDDING_ENDPOINT {
            env_string(
                "INDICATOR_AGENT_OPENCODE_EMBEDDING_ENDPOINT",
                &config.embedding_endpoint,
            )?
        } else {
            config.embedding_endpoint.clone()
        };
        let model = if config.embedding_model_id == DEFAULT_EMBEDDING_MODEL {
            env_string(
                "INDICATOR_AGENT_OPENCODE_EMBEDDING_MODEL",
                &config.embedding_model_id,
            )?
        } else {
            config.embedding_model_id.clone()
        };
        let client = Client::builder()
            .timeout(Duration::from_secs(config.embedding_timeout_seconds))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("could not initialize the OpenCode embeddings client")?;

        Ok(Self {
            client,
            endpoint,
            api_key,
            model,
            model_revision: config.embedding_model_revision,
            dimensions: config.embedding_dimensions,
        })
    }

    pub(crate) fn model_id(&self) -> &str {
        &self.model
    }

    pub(crate) fn model_revision(&self) -> &str {
        &self.model_revision
    }

    pub(crate) async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        if inputs.len() > MAX_EMBEDDING_INPUTS
            || inputs
                .iter()
                .any(|input| input.trim().is_empty() || input.len() > MAX_EMBEDDING_INPUT_BYTES)
        {
            bail!("embedding input is empty or exceeds the supported limits");
        }

        let mut response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .json(&EmbeddingRequest {
                model: &self.model,
                input: inputs,
                encoding_format: "float",
            })
            .send()
            .await
            .context("the OpenCode embeddings endpoint is unavailable")?;
        let status = response.status();
        if !status.is_success() {
            bail!("the OpenCode embeddings endpoint returned HTTP {status}");
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_EMBEDDING_RESPONSE_BYTES as u64)
        {
            bail!("the embeddings response exceeds the allowed size");
        }

        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .context("could not read the embeddings response")?
        {
            if body.len().saturating_add(chunk.len()) > MAX_EMBEDDING_RESPONSE_BYTES {
                bail!("the embeddings response exceeds the allowed size");
            }
            body.extend_from_slice(&chunk);
        }
        let mut response: EmbeddingResponse =
            serde_json::from_slice(&body).context("invalid embeddings response")?;
        if response.data.len() != inputs.len() || response.model != self.model {
            bail!("the embeddings response does not match the request");
        }
        response.data.sort_by_key(|item| item.index);
        if response
            .data
            .iter()
            .enumerate()
            .any(|(index, item)| item.index != index)
        {
            bail!("the embeddings response contains invalid indices");
        }

        response
            .data
            .into_iter()
            .map(|item| {
                if item.embedding.len() != self.dimensions
                    || item.embedding.iter().any(|value| !value.is_finite())
                {
                    bail!("the returned vector has invalid dimensions or values");
                }
                let norm = item
                    .embedding
                    .iter()
                    .map(|value| f64::from(*value) * f64::from(*value))
                    .sum::<f64>()
                    .sqrt();
                if !norm.is_finite() || norm <= f64::EPSILON {
                    bail!("the provider returned a zero embedding vector");
                }
                Ok(item
                    .embedding
                    .into_iter()
                    .map(|value| (f64::from(value) / norm) as f32)
                    .collect())
            })
            .collect()
    }
}

#[derive(serde::Deserialize)]
struct EmbeddingResponse {
    model: String,
    data: Vec<EmbeddingDatum>,
}

#[derive(serde::Deserialize)]
struct EmbeddingDatum {
    index: usize,
    embedding: Vec<f32>,
}

fn build_http_client(timeout: Duration) -> Result<Client> {
    Client::builder()
        .timeout(timeout)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("could not create the HTTP client")
}
