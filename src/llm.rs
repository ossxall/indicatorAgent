use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{
    env,
    time::{Duration, Instant},
};

const DEFAULT_ENDPOINT: &str = "https://opencode.ai/inference/openai/v1/chat/completions";
const DEFAULT_MODEL: &str = "deepseek-v4.1-flash";
const MAX_RESPONSE_BYTES: usize = 1_048_576;

#[derive(Clone)]
pub(crate) struct LlmClient {
    client: Client,
    endpoint: String,
    api_key: String,
    model: String,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: [ChatMessage<'a>; 2],
    temperature: f32,
    max_tokens: u32,
    reasoning_max_tokens: u32,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: AssistantMessage,
}

#[derive(Deserialize)]
struct AssistantMessage {
    content: Option<String>,
}

impl LlmClient {
    pub(crate) fn from_env() -> Result<Self> {
        let api_key = env::var("OPENCODE_API_KEY")
            .context("define OPENCODE_API_KEY para habilitar OpenCode")?;
        if api_key.trim().is_empty() {
            bail!("OPENCODE_API_KEY no puede estar vacía");
        }

        let endpoint =
            env::var("INDICATOR_AGENT_ENDPOINT").unwrap_or_else(|_| DEFAULT_ENDPOINT.to_owned());
        let model = env::var("INDICATOR_AGENT_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
        eprintln!("[indicator-agent] OpenCode configured (model={model})");

        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(120))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .context("no se pudo crear el cliente HTTP")?,
            endpoint,
            api_key,
            model,
        })
    }

    pub(crate) async fn complete(&self, phase: &str, system: &str, user: &str) -> Result<String> {
        let started = Instant::now();
        eprintln!("[indicator-agent] OpenCode request started: {phase}");
        let request = ChatRequest {
            model: &self.model,
            messages: [
                ChatMessage {
                    role: "system",
                    content: system,
                },
                ChatMessage {
                    role: "user",
                    content: user,
                },
            ],
            temperature: 0.1,
            max_tokens: 8192,
            reasoning_max_tokens: 4096,
        };
        let mut response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .json(&request)
            .send()
            .await
            .map_err(|error| {
                let category = if error.is_timeout() {
                    "timeout"
                } else if error.is_connect() {
                    "connection"
                } else {
                    "request"
                };
                eprintln!("[indicator-agent] OpenCode request failed: {phase} ({category})");
                anyhow::anyhow!("falló la conexión con OpenCode ({category})")
            })?;
        let status = response.status();
        if !status.is_success() {
            eprintln!("[indicator-agent] OpenCode request failed: {phase} (HTTP {status})");
            bail!("el proveedor IA respondió con HTTP {status}");
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
        {
            bail!("la respuesta del proveedor IA supera el tamaño permitido");
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = response
                .chunk()
                .await
                .context("no se pudo leer la respuesta del proveedor IA")?;
            let Some(chunk) = chunk else { break };
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                bail!("la respuesta del proveedor IA supera el tamaño permitido");
            }
            bytes.extend_from_slice(&chunk);
        }
        let response: ChatResponse = serde_json::from_slice(&bytes)
            .with_context(|| format!("respuesta OpenCode no válida durante {phase}"))?;
        let content = response
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message.content)
            .filter(|content| !content.trim().is_empty())
            .with_context(|| format!("OpenCode devolvió una respuesta vacía durante {phase}"))?;
        eprintln!(
            "[indicator-agent] OpenCode request completed: {phase} ({:.1}s)",
            started.elapsed().as_secs_f64()
        );
        Ok(content)
    }
}
