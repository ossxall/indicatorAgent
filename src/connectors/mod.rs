mod opencode;
mod opencode_server;
mod openrouter;

pub(crate) use opencode::EmbeddingClient;
pub(crate) use opencode_server::{
    OpenCodeBuildResult, OpenCodeSessionControl, compose_contract_with_opencode,
    edit_contract_with_opencode, implement_with_opencode,
};

use crate::{
    config::{ChatConfig, TokenBudgets},
    session::SessionLogger,
};
use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::{RequestBuilder, Response};
use serde::Serialize;
use serde_json::Value;
use std::{
    env,
    time::{Duration, Instant},
};

const MAX_RESPONSE_BYTES: usize = 1_048_576;

pub(crate) fn env_string(name: &str, default: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        Ok(_) => bail!("{name} must not be empty"),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

fn optional_env(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) => bail!("{name} must not be empty"),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

#[derive(Clone)]
pub(crate) struct AiClient {
    provider: ChatProvider,
    token_budgets: TokenBudgets,
}

#[derive(Clone)]
enum ChatProvider {
    OpenCode(opencode::Connector),
    OpenRouter(openrouter::Connector),
}

impl ChatProvider {
    fn id(&self) -> &'static str {
        match self {
            Self::OpenCode(_) => "OpenCode",
            Self::OpenRouter(_) => "OpenRouter",
        }
    }

    fn model(&self) -> &str {
        match self {
            Self::OpenCode(provider) => provider.model(),
            Self::OpenRouter(provider) => provider.model(),
        }
    }

    fn request(&self, request: &ChatRequest<'_>) -> RequestBuilder {
        match self {
            Self::OpenCode(provider) => provider.request(request),
            Self::OpenRouter(provider) => provider.request(request),
        }
    }
}

#[derive(Serialize)]
pub(super) struct ChatRequest<'a> {
    pub(super) model: &'a str,
    pub(super) messages: Vec<ChatMessage<'a>>,
    pub(super) temperature: f32,
    pub(super) max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_max_tokens: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct ChatMessage<'a> {
    pub(crate) role: &'a str,
    pub(crate) content: &'a str,
}

pub(crate) fn chat_configuration_summary(config: &ChatConfig) -> String {
    match configured_chat_provider_and_model(config) {
        Ok((provider, model)) => {
            format!(
                "  - chat_provider: {provider}\n  - chat_model: {model}\n  - chat_timeout_seconds: {}",
                config.timeout_seconds
            )
        }
        Err(error) => format!(
            "  - chat_provider: unavailable\n  - chat_model: unavailable\n  - chat_configuration_error: {error:#}"
        ),
    }
}

fn configured_chat_provider_and_model(config: &ChatConfig) -> Result<(&'static str, String)> {
    let provider_name = optional_env("INDICATOR_AGENT_PROVIDER")?
        .or_else(|| config.provider.clone())
        .unwrap_or_else(|| "opencode".to_owned());
    if provider_name.trim().is_empty() {
        bail!("chat.provider must not be empty");
    }

    let generic_model = optional_env("INDICATOR_AGENT_MODEL")?;
    match provider_name.trim().to_ascii_lowercase().as_str() {
        "opencode" => Ok((
            "OpenCode",
            configured_model(
                generic_model,
                "INDICATOR_AGENT_OPENCODE_MODEL",
                config.model.as_deref(),
                opencode::DEFAULT_CHAT_MODEL,
            )?,
        )),
        "openrouter" => Ok((
            "OpenRouter",
            configured_model(
                generic_model,
                "INDICATOR_AGENT_OPENROUTER_MODEL",
                config.model.as_deref(),
                openrouter::DEFAULT_CHAT_MODEL,
            )?,
        )),
        _ => bail!(
            "INDICATOR_AGENT_PROVIDER must be opencode or openrouter (received: {provider_name})"
        ),
    }
}

fn configured_model(
    generic_model: Option<String>,
    provider_model_env: &str,
    config_model: Option<&str>,
    default_model: &str,
) -> Result<String> {
    let model = match generic_model {
        Some(model) => model,
        None => match optional_env(provider_model_env)? {
            Some(model) => model,
            None => config_model.unwrap_or(default_model).to_owned(),
        },
    };
    if model.trim().is_empty() {
        bail!("chat.model must not be empty");
    }
    Ok(model)
}

impl AiClient {
    pub(crate) fn from_env(config: &ChatConfig) -> Result<Self> {
        let (provider_name, model) = configured_chat_provider_and_model(config)?;
        let endpoint = optional_env("INDICATOR_AGENT_ENDPOINT")?;
        let timeout = Duration::from_secs(config.timeout_seconds);
        let provider = match provider_name {
            "OpenCode" => ChatProvider::OpenCode(opencode::Connector::from_env(
                endpoint.as_deref(),
                Some(&model),
                timeout,
            )?),
            "OpenRouter" => ChatProvider::OpenRouter(openrouter::Connector::from_env(
                endpoint.as_deref(),
                Some(&model),
                timeout,
                config.token_budgets.openrouter_max_output_tokens,
            )?),
            _ => unreachable!("configured_chat_provider_and_model validates the provider"),
        };
        eprintln!(
            "[indicator-agent] {} configured (model={})",
            provider.id(),
            provider.model()
        );
        Ok(Self {
            provider,
            token_budgets: config.token_budgets.clone(),
        })
    }

    pub(crate) async fn complete(
        &self,
        phase: &str,
        system: &str,
        user: &str,
        session: &SessionLogger,
    ) -> Result<String> {
        self.complete_with_history(phase, system, &[], user, session)
            .await
    }

    pub(crate) async fn complete_with_history(
        &self,
        phase: &str,
        system: &str,
        history: &[ChatMessage<'_>],
        user: &str,
        session: &SessionLogger,
    ) -> Result<String> {
        let started = Instant::now();
        session.record(
            format!("llm/{phase}"),
            "started",
            None,
            None,
            Some(format!(
                "model={}, system_prompt={} characters, user_prompt={} characters",
                self.provider.model(),
                system.chars().count(),
                user.chars().count()
            )),
            None,
            None,
        );
        let result = self.complete_inner(phase, system, history, user).await;
        match &result {
            Ok(output) => session.record(
                format!("llm/{phase}"),
                "completed",
                None,
                Some(started.elapsed()),
                None,
                Some(output.clone()),
                None,
            ),
            Err(error) => session.record(
                format!("llm/{phase}"),
                "failed",
                None,
                Some(started.elapsed()),
                None,
                None,
                Some(format!("{error:#}")),
            ),
        }
        result
    }

    async fn complete_inner(
        &self,
        phase: &str,
        system: &str,
        history: &[ChatMessage<'_>],
        user: &str,
    ) -> Result<String> {
        let started = Instant::now();
        let provider_name = self.provider.id();
        let model = self.provider.model();
        let reasoning_max_tokens = match &self.provider {
            ChatProvider::OpenCode(_) => {
                reasoning_budget_for_model(model, phase, &self.token_budgets)
            }
            ChatProvider::OpenRouter(_) => None,
        };
        let max_tokens = max_output_budget(&self.token_budgets, phase);
        let reasoning_max_tokens_label = reasoning_max_tokens.map_or_else(
            || "not sent".to_owned(),
            |max_tokens| max_tokens.to_string(),
        );
        eprintln!(
            "[indicator-agent] {provider_name} request started: {phase} (model={model}, system_prompt={} characters, user_prompt={} characters, max_tokens={max_tokens}, reasoning_max_tokens={reasoning_max_tokens_label})",
            system.chars().count(),
            user.chars().count()
        );
        let mut messages = Vec::with_capacity(history.len() + 2);
        messages.push(ChatMessage {
            role: "system",
            content: system,
        });
        messages.extend(history.iter().map(|message| ChatMessage {
            role: message.role,
            content: message.content,
        }));
        messages.push(ChatMessage {
            role: "user",
            content: user,
        });
        let request = ChatRequest {
            model,
            messages,
            temperature: 0.1,
            max_tokens,
            reasoning_max_tokens,
        };
        let mut response = self.provider.request(&request).send().await;
        if response.as_ref().is_err_and(reqwest::Error::is_timeout) {
            eprintln!(
                "[indicator-agent] {provider_name} request timed out before response headers: {phase}; retrying once"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
            response = self.provider.request(&request).send().await;
        }
        let mut response = response.map_err(|error| {
            let category = if error.is_timeout() {
                "timeout"
            } else if error.is_connect() {
                "connection"
            } else {
                "request"
            };
            eprintln!(
                "[indicator-agent] {provider_name} request failed: {phase} ({category}, {:.1}s)",
                started.elapsed().as_secs_f64()
            );
            anyhow::anyhow!(
                "connection to {provider_name} failed ({category}): {}",
                error.without_url()
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            let diagnostic = describe_http_error_body(&mut response).await;
            eprintln!(
                "[indicator-agent] {provider_name} request failed: {phase} (HTTP {status}, {:.1}s, {diagnostic})",
                started.elapsed().as_secs_f64(),
            );
            bail!("the AI provider returned HTTP {status}: {diagnostic}");
        }
        eprintln!(
            "[indicator-agent] {provider_name} response headers received: {phase} (HTTP {status}, content_length={:?}, content_type={:?})",
            response.content_length(),
            response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
        );
        if response
            .content_length()
            .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
        {
            eprintln!(
                "[indicator-agent] {provider_name} response rejected: {phase} (declared size exceeds {} bytes)",
                MAX_RESPONSE_BYTES
            );
            bail!("the AI provider response exceeds the allowed size");
        }
        let is_event_stream = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(is_event_stream_content_type);
        if is_event_stream {
            return read_streaming_chat_response(response, provider_name, phase, started).await;
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = match response.chunk().await {
                Ok(chunk) => chunk,
                Err(error) => {
                    eprintln!(
                        "[indicator-agent] {provider_name} response read failed: {phase} ({error}, {:.1}s)",
                        started.elapsed().as_secs_f64()
                    );
                    return Err(error).context("could not read the AI provider response");
                }
            };
            let Some(chunk) = chunk else { break };
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                eprintln!(
                    "[indicator-agent] {provider_name} response rejected: {phase} (streamed size exceeds {} bytes)",
                    MAX_RESPONSE_BYTES
                );
                bail!("the AI provider response exceeds the allowed size");
            }
            bytes.extend_from_slice(&chunk);
        }
        eprintln!(
            "[indicator-agent] {provider_name} response body received: {phase} ({} bytes)",
            bytes.len()
        );
        let response: Value = match serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid response from {provider_name} during {phase}"))
        {
            Ok(response) => response,
            Err(error) => {
                eprintln!(
                    "[indicator-agent] {provider_name} response JSON invalid: {phase}: {error:#}"
                );
                return Err(error);
            }
        };
        let choices = response
            .get("choices")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let text_choice = response
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| {
                choices
                    .iter()
                    .find(|choice| extract_choice_content(choice).is_some())
            });
        let finish_reason = text_choice
            .and_then(|choice| choice.get("finish_reason"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let content = text_choice.and_then(extract_choice_content);
        let Some(content) = content else {
            let diagnostic = describe_response(&response);
            eprintln!(
                "[indicator-agent] {provider_name} response had no usable text: {phase} (elapsed={:.1}s, response_bytes={}, usage={}, {diagnostic})",
                started.elapsed().as_secs_f64(),
                bytes.len(),
                describe_usage(&response)
            );
            bail!(
                "{provider_name} returned a response without text content during {phase}: {diagnostic}"
            );
        };
        if finish_reason == "length" {
            eprintln!(
                "[indicator-agent] {provider_name} response truncated: {phase} (finish_reason=length, content={} characters, elapsed={:.1}s, usage={})",
                content.chars().count(),
                started.elapsed().as_secs_f64(),
                describe_usage(&response)
            );
            bail!("{provider_name} truncated the response during {phase} (finish_reason=length)");
        }
        eprintln!(
            "[indicator-agent] {provider_name} request completed: {phase} (choices={choices}, finish_reason={finish_reason}, content={} characters, elapsed={:.1}s, usage={})",
            content.chars().count(),
            started.elapsed().as_secs_f64(),
            describe_usage(&response)
        );
        Ok(content)
    }
}

fn is_event_stream_content_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/event-stream"))
}

async fn read_streaming_chat_response(
    response: Response,
    provider_name: &str,
    phase: &str,
    started: Instant,
) -> Result<String> {
    let mut stream = response.bytes_stream();
    let mut decoder = ChatSseDecoder::default();
    let mut completion = StreamedChatCompletion::default();
    let mut response_bytes = 0usize;
    let mut done = false;

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(error) => {
                eprintln!(
                    "[indicator-agent] {provider_name} streaming response read failed: {phase} ({error}, {:.1}s)",
                    started.elapsed().as_secs_f64()
                );
                return Err(error).context("could not read the streaming AI provider response");
            }
        };
        response_bytes = response_bytes.saturating_add(chunk.len());
        if response_bytes > MAX_RESPONSE_BYTES {
            eprintln!(
                "[indicator-agent] {provider_name} streaming response rejected: {phase} (streamed size exceeds {} bytes)",
                MAX_RESPONSE_BYTES
            );
            bail!("the AI provider response exceeds the allowed size");
        }

        for data in decoder.push(&chunk).with_context(|| {
            format!("invalid streaming response from {provider_name} during {phase}")
        })? {
            if completion.apply_data(&data)? {
                done = true;
                break;
            }
        }
        if done {
            break;
        }
    }

    if !done {
        for data in decoder.finish().with_context(|| {
            format!("invalid streaming response from {provider_name} during {phase}")
        })? {
            if completion.apply_data(&data)? {
                break;
            }
        }
    }

    eprintln!(
        "[indicator-agent] {provider_name} streaming response body received: {phase} ({} bytes)",
        response_bytes
    );
    if completion.content.trim().is_empty() {
        let usage = completion
            .usage
            .as_ref()
            .map(describe_usage)
            .unwrap_or_else(|| "missing".to_owned());
        eprintln!(
            "[indicator-agent] {provider_name} streaming response had no usable text: {phase} (elapsed={:.1}s, response_bytes={response_bytes}, usage={usage})",
            started.elapsed().as_secs_f64()
        );
        bail!("{provider_name} returned a streaming response without text content during {phase}");
    }
    if completion.finish_reason.as_deref() == Some("length") {
        eprintln!(
            "[indicator-agent] {provider_name} streaming response truncated: {phase} (finish_reason=length, content={} characters, elapsed={:.1}s)",
            completion.content.chars().count(),
            started.elapsed().as_secs_f64()
        );
        bail!(
            "{provider_name} truncated the streaming response during {phase} (finish_reason=length)"
        );
    }

    let finish_reason = completion.finish_reason.as_deref().unwrap_or("unknown");
    let usage = completion
        .usage
        .as_ref()
        .map(describe_usage)
        .unwrap_or_else(|| "missing".to_owned());
    eprintln!(
        "[indicator-agent] {provider_name} streaming request completed: {phase} (choices={}, finish_reason={finish_reason}, content={} characters, elapsed={:.1}s, usage={usage})",
        completion.choices,
        completion.content.chars().count(),
        started.elapsed().as_secs_f64()
    );
    Ok(completion.content)
}

#[derive(Default)]
struct ChatSseDecoder {
    pending_line: Vec<u8>,
    data_lines: Vec<String>,
}

impl ChatSseDecoder {
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        let mut events = Vec::new();
        let mut line_start = 0;
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                self.pending_line
                    .extend_from_slice(&bytes[line_start..index]);
                self.consume_line(&mut events)?;
                line_start = index + 1;
            }
        }
        self.pending_line.extend_from_slice(&bytes[line_start..]);
        if self.pending_line.len() > MAX_RESPONSE_BYTES {
            bail!("the AI provider sent an oversized streaming event line");
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Vec<String>> {
        let mut events = Vec::new();
        if !self.pending_line.is_empty() {
            self.consume_line(&mut events)?;
        }
        self.dispatch_event(&mut events);
        Ok(events)
    }

    fn consume_line(&mut self, events: &mut Vec<String>) -> Result<()> {
        if self.pending_line.last() == Some(&b'\r') {
            self.pending_line.pop();
        }
        let line = std::str::from_utf8(&self.pending_line)
            .context("the AI provider sent a non-UTF-8 streaming event")?;
        if line.is_empty() {
            self.dispatch_event(events);
        } else if !line.starts_with(':') {
            let (field, value) = line.split_once(':').map_or((line, ""), |(field, value)| {
                (field, value.strip_prefix(' ').unwrap_or(value))
            });
            if field == "data" {
                self.data_lines.push(value.to_owned());
            }
        }
        self.pending_line.clear();
        Ok(())
    }

    fn dispatch_event(&mut self, events: &mut Vec<String>) {
        if !self.data_lines.is_empty() {
            events.push(self.data_lines.join("\n"));
            self.data_lines.clear();
        }
    }
}

#[derive(Default)]
struct StreamedChatCompletion {
    content: String,
    finish_reason: Option<String>,
    choices: usize,
    usage: Option<Value>,
}

impl StreamedChatCompletion {
    fn apply_data(&mut self, data: &str) -> Result<bool> {
        if data.trim() == "[DONE]" {
            return Ok(true);
        }
        let event: Value =
            serde_json::from_str(data).context("the AI provider sent invalid streaming JSON")?;
        if event.get("error").is_some_and(|error| !error.is_null()) {
            bail!(
                "the AI provider returned a streaming error: {}",
                describe_http_error(&event)
            );
        }

        if let Some(choices) = event.get("choices").and_then(Value::as_array) {
            self.choices = self.choices.max(choices.len());
            for choice in choices {
                if let Some(delta) = choice.get("delta")
                    && let Some(text) = extract_delta_content(delta)
                {
                    self.content.push_str(&text);
                }
                if let Some(finish_reason) = choice.get("finish_reason").and_then(Value::as_str) {
                    self.finish_reason = Some(finish_reason.to_owned());
                }
            }
        }
        if let Some(usage) = event.get("usage").filter(|usage| !usage.is_null()) {
            self.usage = Some(usage.clone());
        }
        Ok(false)
    }
}

fn extract_delta_content(delta: &Value) -> Option<String> {
    let content = delta.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

async fn describe_http_error_body(response: &mut reqwest::Response) -> String {
    const MAX_ERROR_BODY_BYTES: usize = MAX_RESPONSE_BYTES;

    let mut bytes = Vec::new();
    let mut truncated = false;
    while bytes.len() <= MAX_ERROR_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = (MAX_ERROR_BODY_BYTES + 1).saturating_sub(bytes.len());
                let length = chunk.len().min(remaining);
                bytes.extend_from_slice(&chunk[..length]);
                if length < chunk.len() {
                    truncated = true;
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => return "could not read error details".to_owned(),
        }
    }

    if bytes.len() > MAX_ERROR_BODY_BYTES {
        bytes.truncate(MAX_ERROR_BODY_BYTES);
        truncated = true;
    }
    let body = String::from_utf8_lossy(&bytes);
    let detail = match serde_json::from_slice::<Value>(&bytes) {
        Ok(body) => format!("{}; full body: {body}", describe_http_error(&body)),
        Err(_) => format!("non-JSON error body: {body}"),
    };
    if truncated {
        format!("{detail} [body truncated at {MAX_ERROR_BODY_BYTES} bytes]")
    } else {
        detail
    }
}

fn describe_usage(response: &Value) -> String {
    let Some(usage) = response.get("usage") else {
        return "missing".to_owned();
    };
    let fields = [
        ("prompt_tokens", usage.get("prompt_tokens")),
        ("completion_tokens", usage.get("completion_tokens")),
        ("total_tokens", usage.get("total_tokens")),
        (
            "reasoning_tokens",
            usage
                .get("completion_tokens_details")
                .and_then(|details| details.get("reasoning_tokens")),
        ),
    ];
    let values = fields
        .into_iter()
        .filter_map(|(name, value)| {
            value
                .and_then(Value::as_u64)
                .map(|value| format!("{name}={value}"))
        })
        .collect::<Vec<_>>();
    if values.is_empty() {
        "unavailable".to_owned()
    } else {
        values.join(",")
    }
}

fn reasoning_budget(token_budgets: &TokenBudgets, phase: &str) -> u32 {
    if phase.starts_with("specIndicator") {
        if phase.ends_with("/retry") {
            token_budgets.spec_indicator_retry_reasoning_max_tokens
        } else {
            token_budgets.spec_indicator_reasoning_max_tokens
        }
    } else if phase.ends_with("/retry") {
        token_budgets.retry_reasoning_max_tokens
    } else {
        token_budgets.default_reasoning_max_tokens
    }
}

fn max_output_budget(token_budgets: &TokenBudgets, phase: &str) -> u32 {
    if phase.starts_with("specIndicator") {
        token_budgets.spec_indicator_max_output_tokens
    } else if phase.starts_with("BabelAgent") {
        token_budgets.babel_agent_max_output_tokens
    } else {
        token_budgets.default_max_output_tokens
    }
}

fn reasoning_budget_for_model(
    model: &str,
    phase: &str,
    token_budgets: &TokenBudgets,
) -> Option<u32> {
    if model.starts_with("gpt-") {
        None
    } else {
        Some(reasoning_budget(token_budgets, phase))
    }
}

fn extract_choice_content(choice: &Value) -> Option<String> {
    let content = choice.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn describe_response(response: &Value) -> String {
    let choices = response.get("choices").and_then(Value::as_array);
    let choices_summary = match choices {
        Some(choices) if !choices.is_empty() => {
            let summaries = choices
                .iter()
                .take(3)
                .enumerate()
                .map(|(index, choice)| describe_choice(index, choice))
                .collect::<Vec<_>>()
                .join("; ");
            let remaining = choices.len().saturating_sub(3);
            if remaining == 0 {
                format!("choices=[{summaries}]")
            } else {
                format!("choices=[{summaries}; {remaining} more]")
            }
        }
        Some(_) => "choices=[]".to_owned(),
        None => format!("choices_field={}", value_shape(response.get("choices"))),
    };

    let provider_error = response.get("error").map_or_else(
        || "provider_error=missing".to_owned(),
        |error| {
            let code = error
                .get("code")
                .map_or_else(|| "missing".to_owned(), |value| value_label(Some(value)));
            let error_type = error
                .get("type")
                .map_or_else(|| "missing".to_owned(), |value| value_label(Some(value)));
            let message = error
                .get("message")
                .map_or_else(|| "missing".to_owned(), |value| value_excerpt(Some(value)));
            format!("provider_error=(type={error_type}, code={code}, message={message})")
        },
    );

    format!("{choices_summary}, {provider_error}")
}

fn describe_choice(index: usize, choice: &Value) -> String {
    let message = choice.get("message");
    let message_keys = message
        .and_then(Value::as_object)
        .map(|message| {
            message
                .keys()
                .take(12)
                .map(|key| format!("{key:?}"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_else(|| "unavailable".to_owned());
    let role = message
        .and_then(|message| message.get("role"))
        .map_or_else(|| "missing".to_owned(), |value| value_label(Some(value)));
    let content = message
        .and_then(|message| message.get("content"))
        .map_or_else(|| "missing".to_owned(), |value| value_shape(Some(value)));
    let refusal = message
        .and_then(|message| message.get("refusal"))
        .map_or_else(|| "missing".to_owned(), |value| value_excerpt(Some(value)));
    let tool_calls = message
        .and_then(|message| message.get("tool_calls"))
        .map_or_else(|| "missing".to_owned(), |value| value_shape(Some(value)));
    let reasoning = ["reasoning_content", "reasoning", "analysis"]
        .iter()
        .filter_map(|key| {
            message
                .and_then(|message| message.get(*key))
                .map(|value| format!("{key}={}", value_shape(Some(value))))
        })
        .collect::<Vec<_>>();
    let reasoning = if reasoning.is_empty() {
        "missing".to_owned()
    } else {
        reasoning.join(",")
    };
    let finish_reason = choice
        .get("finish_reason")
        .map_or_else(|| "missing".to_owned(), |value| value_label(Some(value)));

    format!(
        "choice[{index}](finish_reason={finish_reason}, role={role}, content={content}, refusal={refusal}, tool_calls={tool_calls}, reasoning={reasoning}, message_keys=[{message_keys}])"
    )
}

fn value_shape(value: Option<&Value>) -> String {
    match value {
        None => "missing".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::String(text)) => format!("string({} chars)", text.chars().count()),
        Some(Value::Array(values)) => format!("array({} items)", values.len()),
        Some(Value::Object(values)) => format!("object({} keys)", values.len()),
        Some(Value::Bool(_)) => "boolean".to_owned(),
        Some(Value::Number(_)) => "number".to_owned(),
    }
}

fn value_label(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => {
            let shortened = text.chars().take(80).collect::<String>();
            format!("string({shortened:?})")
        }
        _ => value_shape(value),
    }
}

fn value_excerpt(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => {
            let mut shortened = text.chars().take(240).collect::<String>();
            if text.chars().count() > 240 {
                shortened.push('…');
            }
            format!("string({shortened:?})")
        }
        _ => value_shape(value),
    }
}

fn describe_http_error(body: &Value) -> String {
    let error = body.get("error");
    let code = error
        .and_then(|error| error.get("code"))
        .map_or_else(|| "unknown".to_owned(), |value| value_label(Some(value)));
    let message = error
        .and_then(|error| error.get("message"))
        .or_else(|| body.get("message"))
        .map_or_else(
            || "no message".to_owned(),
            |value| match value {
                Value::String(message) => message.clone(),
                other => other.to_string(),
            },
        );

    format!("provider_error=(code={code}, message={message})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_text_from_string_or_text_blocks() {
        let string_choice = json!({"message": {"content": "indicator code"}});
        assert_eq!(
            extract_choice_content(&string_choice).as_deref(),
            Some("indicator code")
        );

        let blocks_choice = json!({"message": {"content": [
            {"type": "text", "text": "first"},
            {"type": "text", "text": "second"}
        ]}});
        assert_eq!(
            extract_choice_content(&blocks_choice).as_deref(),
            Some("first\nsecond")
        );
    }

    #[test]
    fn event_stream_content_type_is_case_insensitive_and_allows_parameters() {
        assert!(is_event_stream_content_type("text/event-stream"));
        assert!(is_event_stream_content_type(
            "Text/Event-Stream; charset=utf-8"
        ));
        assert!(!is_event_stream_content_type("application/json"));
    }

    #[test]
    fn sse_decoder_handles_split_utf8_crlf_and_multiple_events() {
        let mut decoder = ChatSseDecoder::default();
        let mut completion = StreamedChatCompletion::default();

        assert!(
            decoder
                .push(b": heartbeat\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"caf")
                .unwrap()
                .is_empty()
        );
        assert!(decoder.push(b"\xc3").unwrap().is_empty());
        let events = decoder
            .push(
                b"\xa9\"},\"finish_reason\":null}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"!\"},\"finish_reason\":\"stop\"}]}\r\n\r\ndata: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}\r\n\r\ndata: [DONE]\r\n\r\n",
            )
            .unwrap();

        let mut done = false;
        for event in events {
            done |= completion.apply_data(&event).unwrap();
        }

        assert!(done);
        assert_eq!(completion.content, "café!");
        assert_eq!(completion.finish_reason.as_deref(), Some("stop"));
        assert_eq!(completion.choices, 1);
        assert_eq!(completion.usage.as_ref().unwrap()["total_tokens"], 16);
        assert!(decoder.finish().unwrap().is_empty());
    }

    #[test]
    fn sse_decoder_dispatches_a_final_event_at_eof() {
        let mut decoder = ChatSseDecoder::default();

        assert!(
            decoder
                .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"complete\"}}]}")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            decoder.finish().unwrap(),
            vec![r#"{"choices":[{"delta":{"content":"complete"}}]}"#]
        );
    }

    #[test]
    fn streamed_completion_rejects_provider_errors_and_invalid_json() {
        let mut completion = StreamedChatCompletion::default();
        assert!(
            completion
                .apply_data(r#"{"error":{"code":"busy","message":"try later"}}"#)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        assert!(
            completion
                .apply_data("not-json")
                .unwrap_err()
                .to_string()
                .contains("invalid streaming JSON")
        );
    }

    #[test]
    fn generation_phases_use_their_reasoning_budgets() {
        let budgets = TokenBudgets::default();
        assert_eq!(reasoning_budget(&budgets, "specIndicator"), 4_096);
        assert_eq!(reasoning_budget(&budgets, "specIndicator/retry"), 2_048);
        assert_eq!(
            reasoning_budget(&budgets, "Interpreter"),
            budgets.default_reasoning_max_tokens
        );
        assert_eq!(
            reasoning_budget(&budgets, "Interpreter/retry"),
            budgets.retry_reasoning_max_tokens
        );
    }

    #[test]
    fn specification_generation_uses_a_64k_output_budget() {
        let budgets = TokenBudgets::default();
        assert_eq!(max_output_budget(&budgets, "specIndicator"), 65_536);
        assert_eq!(max_output_budget(&budgets, "specIndicator/retry"), 65_536);
        assert_eq!(
            max_output_budget(&budgets, "Interpreter"),
            budgets.default_max_output_tokens
        );
    }

    #[test]
    fn babel_agent_translation_uses_a_16k_output_budget() {
        assert_eq!(
            max_output_budget(&TokenBudgets::default(), "BabelAgent/translation"),
            16_384
        );
    }

    #[test]
    fn reasoning_token_limit_is_omitted_for_gpt_models() {
        assert_eq!(
            reasoning_budget_for_model("gpt-6-luna", "Interpreter", &TokenBudgets::default()),
            None
        );
        assert_eq!(
            reasoning_budget_for_model(
                "deepseek-v4.1-flash",
                "Interpreter",
                &TokenBudgets::default()
            ),
            Some(TokenBudgets::default().default_reasoning_max_tokens)
        );

        let request = ChatRequest {
            model: "gpt-6-luna",
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: "system",
                },
                ChatMessage {
                    role: "user",
                    content: "user",
                },
            ],
            temperature: 0.1,
            max_tokens: 8192,
            reasoning_max_tokens: None,
        };
        let serialized = serde_json::to_value(request).unwrap();
        assert!(serialized.get("reasoning_max_tokens").is_none());
    }

    #[test]
    fn usage_diagnostic_reports_token_counts_without_other_response_data() {
        let response = json!({
            "usage": {
                "prompt_tokens": 123,
                "completion_tokens": 456,
                "total_tokens": 579,
                "completion_tokens_details": { "reasoning_tokens": 300 }
            }
        });
        assert_eq!(
            describe_usage(&response),
            "prompt_tokens=123,completion_tokens=456,total_tokens=579,reasoning_tokens=300"
        );
        assert_eq!(describe_usage(&json!({})), "missing");
    }

    #[test]
    fn http_error_diagnostic_extracts_only_bounded_provider_details() {
        let body = json!({
            "error": {
                "code": "invalid_request",
                "message": "Unsupported request parameter"
            }
        });
        let diagnostic = describe_http_error(&body);
        assert!(diagnostic.contains("invalid_request"));
        assert!(diagnostic.contains("Unsupported request parameter"));
        assert!(!diagnostic.contains("private prompt"));
    }

    #[test]
    fn no_content_diagnostic_explains_response_shape_without_logging_reasoning() {
        let response = json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "refusal": "The response was refused",
                    "reasoning_content": "private reasoning",
                    "tool_calls": []
                }
            }]
        });

        let diagnostic = describe_response(&response);
        assert!(diagnostic.contains("finish_reason=string(\"stop\")"));
        assert!(diagnostic.contains("content=null"));
        assert!(diagnostic.contains("refusal=string(\"The response was refused\")"));
        assert!(diagnostic.contains("reasoning_content=string(17 chars)"));
        assert!(!diagnostic.contains("private reasoning"));
    }
}
