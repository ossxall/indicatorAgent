use crate::{config::OpenCodeServerConfig, session::SessionLogger};
use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fs,
    net::{IpAddr, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval, sleep, timeout},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_LOG_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SESSION_LOG_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const MAX_SESSION_LOG_EVENT_BYTES: usize = 1_048_576;
const MAX_READY_POLL_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) struct OpenCodeBuildResult {
    pub(crate) session_id: String,
    pub(crate) server_version: String,
    pub(crate) generated_files: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenCodeTask {
    SpecBuilder,
    ContractBuilder,
    QuickEdit,
}

impl OpenCodeTask {
    fn stage(self) -> &'static str {
        match self {
            Self::SpecBuilder => "specBuilder",
            Self::ContractBuilder => "contractBuilder",
            Self::QuickEdit => "quickEdit",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::SpecBuilder => "implementation",
            Self::ContractBuilder => "contract",
            Self::QuickEdit => "quick edit",
        }
    }
}

#[derive(Clone)]
struct ApiClient {
    client: Client,
    stream_client: Client,
    base_url: String,
    password: Option<String>,
    timeout: Duration,
}

#[derive(Deserialize)]
struct DataEnvelope<T> {
    data: T,
}

#[derive(Deserialize)]
struct ServerInfo {
    version: String,
}

#[derive(Deserialize)]
struct SessionInfo {
    id: String,
}

#[derive(Deserialize)]
struct SessionOutcome {
    outcome: Option<String>,
}

#[derive(Deserialize)]
struct SessionMessages {
    data: Vec<Value>,
}

#[derive(Default)]
struct SseFrameDecoder {
    pending_line: Vec<u8>,
    event_name: Option<String>,
    data_lines: Vec<String>,
    frame_bytes: usize,
    discarding_oversized_frame: bool,
    discarding_oversized_line: bool,
}

struct SseFrame {
    event_name: Option<String>,
    data: String,
}

#[derive(Deserialize)]
struct SessionInterruptResponse {
    interrupted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateSessionRequest<'a> {
    title: String,
    agent: &'a str,
    model: &'a ModelReference,
    location: SessionLocation<'a>,
    permissions: Vec<PermissionRule>,
}

#[derive(Serialize)]
struct ModelReference {
    id: String,
    #[serde(rename = "providerID")]
    provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
}

#[derive(Serialize)]
struct SessionLocation<'a> {
    directory: &'a str,
}

#[derive(Serialize)]
struct PermissionRule {
    action: &'static str,
    resource: String,
    effect: &'static str,
}

#[derive(Serialize)]
struct PromptRequest<'a> {
    text: &'a str,
}

struct ManagedServer {
    child: Child,
    stopped: bool,
}

#[derive(Clone, Default)]
pub(crate) struct OpenCodeSessionControl {
    active_session: Arc<Mutex<Option<ActiveOpenCodeSession>>>,
}

#[derive(Clone)]
struct ActiveOpenCodeSession {
    client: ApiClient,
    session_id: String,
}

pub(crate) struct OpenCodeInterruptResult {
    pub(crate) session_id: String,
    pub(crate) interrupted: bool,
}

impl ManagedServer {
    fn start(binary: &str, project_root: &Path, password: &str) -> Result<(Self, String)> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .context("could not reserve a loopback port for OpenCode")?;
        let port = listener
            .local_addr()
            .context("could not read the reserved OpenCode port")?
            .port();
        drop(listener);

        let child = Command::new(binary)
            .arg("serve")
            .arg("--hostname")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .current_dir(project_root)
            .env("OPENCODE_PASSWORD", password)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("could not start `{binary} serve`"))?;

        Ok((
            Self {
                child,
                stopped: false,
            },
            format!("http://127.0.0.1:{port}"),
        ))
    }

    async fn stop(mut self) -> Result<()> {
        if self
            .child
            .try_wait()
            .context("could not inspect the managed OpenCode server")?
            .is_none()
        {
            if let Err(error) = self.child.start_kill()
                && self
                    .child
                    .try_wait()
                    .context("could not inspect the managed OpenCode server")?
                    .is_none()
            {
                return Err(error).context("could not stop the managed OpenCode server");
            }
            self.child
                .wait()
                .await
                .context("could not reap the managed OpenCode server")?;
        }
        self.stopped = true;
        Ok(())
    }
}

impl Drop for ManagedServer {
    fn drop(&mut self) {
        if !self.stopped
            && let Err(error) = self.child.start_kill()
        {
            eprintln!("[indicator-agent] could not stop managed OpenCode server: {error}");
        }
    }
}

impl ApiClient {
    fn new(base_url: &str, password: Option<String>, timeout: Duration) -> Result<Self> {
        let base_url = normalize_server_url(base_url, password.is_some())?;
        let client = Client::builder()
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .context("could not initialize the OpenCode server API client")?;
        // Session logs are an open-ended SSE response. Keep a separate client
        // without a total request timeout so an idle but healthy stream stays open.
        let stream_client = Client::builder()
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("could not initialize the OpenCode session-log client")?;
        Ok(Self {
            client,
            stream_client,
            base_url,
            password,
            timeout,
        })
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.authenticate(self.client.get(format!("{}{path}", self.base_url)))
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.authenticate(self.client.post(format!("{}{path}", self.base_url)))
    }

    fn stream_get(&self, path: &str) -> RequestBuilder {
        self.authenticate(self.stream_client.get(format!("{}{path}", self.base_url)))
    }

    fn authenticate(&self, request: RequestBuilder) -> RequestBuilder {
        match &self.password {
            Some(password) => request.basic_auth("opencode", Some(password)),
            None => request,
        }
    }

    async fn server_info(&self) -> Result<ServerInfo> {
        let response = self
            .get("/api/info")
            .send()
            .await
            .context("could not connect to the OpenCode server")?;
        self.decode_json(response, "checking OpenCode server readiness")
            .await
    }

    async fn wait_until_ready(
        &self,
        child: &mut Child,
        startup_timeout: Duration,
    ) -> Result<ServerInfo> {
        let deadline = Instant::now() + startup_timeout;
        loop {
            if let Some(status) = child
                .try_wait()
                .context("could not inspect the OpenCode server process")?
            {
                bail!("`opencode serve` exited during startup ({status})");
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            let request_timeout = remaining.min(Duration::from_secs(2));
            match self.get("/api/info").timeout(request_timeout).send().await {
                Ok(response) if response.status().is_success() => {
                    return self
                        .decode_json(response, "checking OpenCode server readiness")
                        .await;
                }
                Ok(response) if response.status() == StatusCode::UNAUTHORIZED => {
                    bail!("the managed OpenCode server rejected its configured password");
                }
                Ok(response) => {
                    return self
                        .decode_json(response, "checking OpenCode server readiness")
                        .await;
                }
                Err(error) if !error.is_connect() && !error.is_timeout() => {
                    return Err(error).context("could not check OpenCode server readiness");
                }
                _ => {}
            }

            if Instant::now() >= deadline {
                bail!("OpenCode server did not become ready before the startup timeout");
            }
            sleep(MAX_READY_POLL_INTERVAL).await;
        }
    }

    async fn create_session(
        &self,
        project_root: &Path,
        output_directory: &Path,
        workflow_session_id: &str,
        agent: &str,
        model: &ModelReference,
        task: OpenCodeTask,
    ) -> Result<String> {
        let output_relative = output_directory
            .strip_prefix(project_root)
            .context("indicator output directory is outside the OpenCode workspace")?
            .to_string_lossy()
            .replace('\\', "/");
        let output_absolute = output_directory.to_string_lossy().replace('\\', "/");
        let permissions = builder_permissions(&output_relative, &output_absolute, task);
        let project_directory = project_root.to_string_lossy().into_owned();
        let response = self
            .post("/api/session")
            .json(&CreateSessionRequest {
                title: format!("Indicator {} {workflow_session_id}", task.title()),
                agent,
                model,
                location: SessionLocation {
                    directory: &project_directory,
                },
                permissions,
            })
            .send()
            .await
            .context("could not create an OpenCode implementation session")?;
        let envelope: DataEnvelope<SessionInfo> = self
            .decode_json(response, "creating an OpenCode implementation session")
            .await?;
        Ok(envelope.data.id)
    }

    async fn submit_prompt(&self, session_id: &str, prompt: &str) -> Result<()> {
        let response = self
            .post(&format!("/api/session/{session_id}/prompt"))
            .json(&PromptRequest { text: prompt })
            .send()
            .await
            .context("could not send the implementation prompt to OpenCode")?;
        self.ensure_success(response, "sending the implementation prompt")
            .await
    }

    async fn wait_for_session(&self, session_id: &str) -> Result<()> {
        let response = self
            .post(&format!("/api/experimental/session/{session_id}/wait"))
            .timeout(self.timeout)
            .send()
            .await
            .context("waiting for OpenCode to finish the implementation failed")?;
        self.ensure_success(response, "waiting for OpenCode to finish")
            .await
    }

    async fn open_session_log(&self, session_id: &str) -> Result<Response> {
        let request = self.stream_get(&format!(
            "/api/experimental/session/{session_id}/log?follow=true"
        ));
        let response = timeout(SESSION_LOG_CONNECT_TIMEOUT, request.send())
            .await
            .context("timed out connecting to the OpenCode session log")?
            .context("could not connect to the OpenCode session log")?;
        let status = response.status();
        if !status.is_success() {
            bail!("OpenCode returned HTTP {status} while opening the session log");
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !content_type
            .to_ascii_lowercase()
            .starts_with("text/event-stream")
        {
            bail!("OpenCode session log did not return an SSE stream");
        }
        Ok(response)
    }

    async fn verify_session(&self, session_id: &str) -> Result<()> {
        let response = self
            .get(&format!("/api/session/{session_id}"))
            .send()
            .await
            .context("could not retrieve the completed OpenCode session")?;
        let session: DataEnvelope<SessionOutcome> = self
            .decode_json(response, "retrieving the completed OpenCode session")
            .await?;

        let response = self
            .get(&format!(
                "/api/session/{session_id}/message?limit=10&order=desc&type=assistant"
            ))
            .send()
            .await
            .context("could not retrieve the OpenCode implementation result")?;
        let messages: SessionMessages = self
            .decode_json(response, "retrieving the OpenCode implementation result")
            .await?;
        let assistant = messages
            .data
            .iter()
            .find(|message| message.get("type").and_then(Value::as_str) == Some("assistant"))
            .context("OpenCode finished without an assistant result")?;

        if assistant.get("error").is_some_and(|error| !error.is_null()) {
            bail!("OpenCode reported an error while implementing the specification");
        }

        match session.data.outcome.as_deref() {
            Some("succeeded") => Ok(()),
            Some("failed") => bail!("OpenCode marked the implementation session as failed"),
            Some("interrupted") => bail!("OpenCode implementation was interrupted"),
            Some(other) => bail!("OpenCode returned an unknown session outcome `{other}`"),
            None if assistant.get("finish").and_then(Value::as_str) == Some("stop") => Ok(()),
            None => bail!("OpenCode did not report a successful implementation finish"),
        }
    }

    async fn interrupt_session(&self, session_id: &str) -> Result<bool> {
        let mut endpoint = Url::parse(&format!("{}/", self.base_url))
            .context("could not construct the OpenCode interrupt URL")?;
        endpoint
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("OpenCode server URL cannot accept a session path"))?
            .extend(["api", "session", session_id, "interrupt"]);
        endpoint.query_pairs_mut().append_pair("resume", "false");

        let response = self
            .authenticate(self.client.post(endpoint))
            .timeout(INTERRUPT_TIMEOUT)
            .send()
            .await
            .context("could not interrupt the active OpenCode session")?;
        let result: SessionInterruptResponse = self
            .decode_json(response, "interrupting the active OpenCode session")
            .await?;
        Ok(result.interrupted)
    }

    async fn decode_json<T: DeserializeOwned>(
        &self,
        response: Response,
        operation: &str,
    ) -> Result<T> {
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            bail!("OpenCode rejected the API credentials while {operation}");
        }
        if !status.is_success() {
            bail!("OpenCode returned HTTP {status} while {operation}");
        }
        response
            .json()
            .await
            .with_context(|| format!("OpenCode returned an invalid response while {operation}"))
    }

    async fn ensure_success(&self, response: Response, operation: &str) -> Result<()> {
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            bail!("OpenCode rejected the API credentials while {operation}");
        }
        if !status.is_success() {
            bail!("OpenCode returned HTTP {status} while {operation}");
        }
        Ok(())
    }
}

impl SseFrameDecoder {
    fn push(&mut self, bytes: &[u8]) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        for byte in bytes {
            if *byte == b'\n' {
                if self.discarding_oversized_line {
                    self.discarding_oversized_line = false;
                    self.frame_bytes = self.frame_bytes.saturating_add(1);
                    continue;
                }
                if self.pending_line.last() == Some(&b'\r') {
                    self.pending_line.pop();
                }
                let line = String::from_utf8_lossy(&self.pending_line).into_owned();
                self.pending_line.clear();
                self.consume_line(&line, &mut frames);
                self.frame_bytes = self.frame_bytes.saturating_add(1);
            } else if !self.discarding_oversized_line {
                self.pending_line.push(*byte);
                self.frame_bytes = self.frame_bytes.saturating_add(1);
                if self.frame_bytes > MAX_SESSION_LOG_EVENT_BYTES {
                    self.discarding_oversized_frame = true;
                    self.discarding_oversized_line = true;
                    self.event_name = None;
                    self.data_lines.clear();
                    self.pending_line.clear();
                }
            }
        }
        frames
    }

    fn consume_line(&mut self, line: &str, frames: &mut Vec<SseFrame>) {
        if line.is_empty() {
            if !self.discarding_oversized_frame
                && (!self.data_lines.is_empty() || self.event_name.is_some())
            {
                frames.push(SseFrame {
                    event_name: self.event_name.take(),
                    data: self.data_lines.join("\n"),
                });
            }
            self.event_name = None;
            self.data_lines.clear();
            self.frame_bytes = 0;
            self.discarding_oversized_frame = false;
            self.discarding_oversized_line = false;
            return;
        }

        if self.discarding_oversized_frame || line.starts_with(':') {
            return;
        }
        let (field, value) = line.split_once(':').map_or((line, ""), |(field, value)| {
            (field, value.strip_prefix(' ').unwrap_or(value))
        });
        match field {
            "event" => self.event_name = Some(value.to_owned()),
            "data" => self.data_lines.push(value.to_owned()),
            _ => {}
        }
    }
}

async fn monitor_session_log(
    client: ApiClient,
    session_id: String,
    task: OpenCodeTask,
    operation_started: Instant,
    mut stop: oneshot::Receiver<()>,
) {
    let response = tokio::select! {
        _ = &mut stop => return,
        response = client.open_session_log(&session_id) => response,
    };

    let response = match response {
        Ok(response) => response,
        Err(error) => {
            eprintln!(
                "[indicator-agent] {} OpenCode session log unavailable; completion wait continues (session={}, elapsed={:.1}s, reason={error:#})",
                task.stage(),
                session_id,
                operation_started.elapsed().as_secs_f64()
            );
            monitor_without_session_log(
                &task,
                &session_id,
                operation_started,
                "unavailable",
                None,
                &mut stop,
            )
            .await;
            return;
        }
    };

    eprintln!(
        "[indicator-agent] {} OpenCode session log connected (session={}, elapsed={:.1}s)",
        task.stage(),
        session_id,
        operation_started.elapsed().as_secs_f64()
    );
    let mut stream = response.bytes_stream();
    let mut decoder = SseFrameDecoder::default();
    let mut last_event: Option<(String, Instant)> = None;
    let mut heartbeat = interval(SESSION_LOG_HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let mut stream_open = true;

    loop {
        if !stream_open {
            monitor_without_session_log(
                &task,
                &session_id,
                operation_started,
                "disconnected",
                last_event.as_ref(),
                &mut stop,
            )
            .await;
            return;
        }

        tokio::select! {
            _ = &mut stop => return,
            _ = heartbeat.tick() => {
                log_session_heartbeat(
                    &task,
                    &session_id,
                    operation_started,
                    "connected",
                    last_event.as_ref(),
                );
            }
            chunk = stream.next() => match chunk {
                Some(Ok(chunk)) => {
                    for frame in decoder.push(&chunk) {
                        if let Some((event_type, tool_name)) = summarize_session_log_frame(&frame) {
                            let should_log = should_log_session_event(&event_type);
                            let summary = tool_name
                                .map(|name| format!("{event_type} tool={name}"))
                                .unwrap_or(event_type);
                            if should_log {
                                eprintln!(
                                    "[indicator-agent] {} OpenCode event (session={}, elapsed={:.1}s, event={summary})",
                                    task.stage(),
                                    session_id,
                                    operation_started.elapsed().as_secs_f64()
                                );
                            }
                            last_event = Some((summary, Instant::now()));
                        }
                    }
                }
                Some(Err(error)) => {
                    eprintln!(
                        "[indicator-agent] {} OpenCode session log disconnected; completion wait continues (session={}, elapsed={:.1}s, reason={error})",
                        task.stage(),
                        session_id,
                        operation_started.elapsed().as_secs_f64()
                    );
                    stream_open = false;
                }
                None => {
                    eprintln!(
                        "[indicator-agent] {} OpenCode session log closed; completion wait continues (session={}, elapsed={:.1}s)",
                        task.stage(),
                        session_id,
                        operation_started.elapsed().as_secs_f64()
                    );
                    stream_open = false;
                }
            }
        }
    }
}

async fn monitor_without_session_log(
    task: &OpenCodeTask,
    session_id: &str,
    operation_started: Instant,
    stream_status: &'static str,
    last_event: Option<&(String, Instant)>,
    stop: &mut oneshot::Receiver<()>,
) {
    let mut heartbeat = interval(SESSION_LOG_HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.tick().await;
    loop {
        tokio::select! {
            _ = &mut *stop => return,
            _ = heartbeat.tick() => {
                log_session_heartbeat(
                    task,
                    session_id,
                    operation_started,
                    stream_status,
                    last_event,
                );
            }
        }
    }
}

fn log_session_heartbeat(
    task: &OpenCodeTask,
    session_id: &str,
    operation_started: Instant,
    stream_status: &str,
    last_event: Option<&(String, Instant)>,
) {
    let (last_event_summary, event_idle) = match last_event {
        Some((summary, at)) => (
            summary.as_str(),
            format!("{:.1}s", at.elapsed().as_secs_f64()),
        ),
        None => ("none", "n/a".to_owned()),
    };
    eprintln!(
        "[indicator-agent] {} OpenCode wait heartbeat (session={}, elapsed={:.1}s, log_stream={}, last_event={}, event_idle={})",
        task.stage(),
        session_id,
        operation_started.elapsed().as_secs_f64(),
        stream_status,
        last_event_summary,
        event_idle
    );
}

fn summarize_session_log_frame(frame: &SseFrame) -> Option<(String, Option<String>)> {
    let payload = decode_session_log_payload(&frame.data);
    let event_type = payload
        .as_ref()
        .and_then(|payload| payload.get("type"))
        .and_then(Value::as_str)
        .or(frame.event_name.as_deref())?;
    if !is_safe_session_log_event_type(event_type) {
        return None;
    }
    let tool_name = if event_type.starts_with("session.tool.") {
        payload
            .as_ref()
            .and_then(|payload| payload.pointer("/data/name"))
            .and_then(Value::as_str)
            .filter(|name| is_safe_log_label(name))
            .map(str::to_owned)
    } else {
        None
    };
    Some((event_type.to_owned(), tool_name))
}

fn decode_session_log_payload(raw: &str) -> Option<Value> {
    let mut payload = serde_json::from_str::<Value>(raw).ok()?;
    for _ in 0..4 {
        if let Some(event_type) = payload.get("type").and_then(Value::as_str)
            && (event_type.starts_with("session.") || event_type == "log.synced")
        {
            return Some(payload);
        }
        match &payload {
            Value::String(encoded) => payload = serde_json::from_str(encoded).ok()?,
            Value::Object(object) => match object.get("data") {
                Some(Value::String(encoded)) => payload = serde_json::from_str(encoded).ok()?,
                Some(nested @ Value::Object(_)) => payload = nested.clone(),
                _ => return Some(payload),
            },
            _ => return Some(payload),
        }
    }
    Some(payload)
}

fn is_safe_session_log_event_type(event_type: &str) -> bool {
    (event_type == "log.synced" || event_type.starts_with("session."))
        && is_safe_log_label(event_type)
}

fn should_log_session_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "log.synced"
            | "session.execution.started"
            | "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
            | "session.step.started"
            | "session.step.first-token"
            | "session.step.ended"
            | "session.step.failed"
            | "session.tool.called"
            | "session.tool.success"
            | "session.tool.failed"
            | "session.retry.scheduled"
            | "session.compaction.started"
            | "session.compaction.ended"
            | "session.compaction.failed"
    )
}

fn is_safe_log_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

async fn stop_session_log_monitor(monitor: JoinHandle<()>) {
    monitor.abort();
    if let Err(error) = monitor.await
        && !error.is_cancelled()
    {
        eprintln!("[indicator-agent] OpenCode session log monitor failed: {error}");
    }
}

impl OpenCodeSessionControl {
    fn register(&self, client: ApiClient, session_id: String) -> Result<()> {
        let mut active_session = self
            .active_session
            .lock()
            .map_err(|_| anyhow::anyhow!("OpenCode session control lock was poisoned"))?;
        *active_session = Some(ActiveOpenCodeSession { client, session_id });
        Ok(())
    }

    fn clear(&self, session_id: &str) -> Result<()> {
        let mut active_session = self
            .active_session
            .lock()
            .map_err(|_| anyhow::anyhow!("OpenCode session control lock was poisoned"))?;
        if active_session
            .as_ref()
            .is_some_and(|active| active.session_id == session_id)
        {
            *active_session = None;
        }
        Ok(())
    }

    pub(crate) async fn interrupt_active(&self) -> Result<Option<OpenCodeInterruptResult>> {
        let active_session = self
            .active_session
            .lock()
            .map_err(|_| anyhow::anyhow!("OpenCode session control lock was poisoned"))?
            .clone();
        let Some(active_session) = active_session else {
            return Ok(None);
        };
        let interrupted = active_session
            .client
            .interrupt_session(&active_session.session_id)
            .await
            .with_context(|| {
                format!(
                    "could not interrupt OpenCode session {}",
                    active_session.session_id
                )
            })?;
        Ok(Some(OpenCodeInterruptResult {
            session_id: active_session.session_id,
            interrupted,
        }))
    }
}

pub(crate) async fn implement_with_opencode(
    config: &OpenCodeServerConfig,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
    project_root: &Path,
    output_directory: &Path,
    workflow_session_id: &str,
    prompt: &str,
) -> Result<OpenCodeBuildResult> {
    run_opencode(
        config,
        session,
        project_root,
        output_directory,
        workflow_session_id,
        prompt,
        OpenCodeTask::SpecBuilder,
        session_control,
    )
    .await
}

pub(crate) async fn compose_contract_with_opencode(
    config: &OpenCodeServerConfig,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
    project_root: &Path,
    output_directory: &Path,
    workflow_session_id: &str,
    prompt: &str,
) -> Result<OpenCodeBuildResult> {
    run_opencode(
        config,
        session,
        project_root,
        output_directory,
        workflow_session_id,
        prompt,
        OpenCodeTask::ContractBuilder,
        session_control,
    )
    .await
}

pub(crate) async fn edit_contract_with_opencode(
    config: &OpenCodeServerConfig,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
    project_root: &Path,
    output_directory: &Path,
    workflow_session_id: &str,
    prompt: &str,
) -> Result<OpenCodeBuildResult> {
    run_opencode(
        config,
        session,
        project_root,
        output_directory,
        workflow_session_id,
        prompt,
        OpenCodeTask::QuickEdit,
        session_control,
    )
    .await
}

async fn run_opencode(
    config: &OpenCodeServerConfig,
    session: &SessionLogger,
    project_root: &Path,
    output_directory: &Path,
    workflow_session_id: &str,
    prompt: &str,
    task: OpenCodeTask,
    session_control: &OpenCodeSessionControl,
) -> Result<OpenCodeBuildResult> {
    let model = parse_model_reference(&config.model)?;
    let project_root = project_root
        .canonicalize()
        .context("could not resolve the OpenCode workspace")?;
    let output_directory = output_directory
        .canonicalize()
        .context("could not resolve the indicator output directory")?;
    output_directory
        .strip_prefix(&project_root)
        .context("indicator output directory must be inside the OpenCode workspace")?;

    let timeout = Duration::from_secs(config.timeout_seconds);
    let startup_timeout = Duration::from_secs(config.startup_timeout_seconds);
    let mut managed_server = None;
    let (base_url, password) = match &config.server_url {
        Some(server_url) => (server_url.clone(), config.server_password.clone()),
        None => {
            let password = match &config.server_password {
                Some(password) => password.clone(),
                None => generate_server_password()?,
            };
            let (server, base_url) =
                ManagedServer::start(&config.binary, &project_root, &password)?;
            managed_server = Some(server);
            (base_url, Some(password))
        }
    };

    let result = async {
        let client = ApiClient::new(&base_url, password, timeout)?;
        eprintln!(
            "[indicator-agent] {} creating OpenCode session (workflow_session_id={workflow_session_id})",
            task.stage()
        );
        let server_info = if let Some(server) = managed_server.as_mut() {
            client
                .wait_until_ready(&mut server.child, startup_timeout)
                .await?
        } else {
            client.server_info().await?
        };
        eprintln!(
            "[indicator-agent] {} OpenCode server ready (version={server_version})",
            task.stage(),
            server_version = server_info.version
        );
        let opencode_session_id = client
            .create_session(
                &project_root,
                &output_directory,
                workflow_session_id,
                &config.agent,
                &model,
                task,
            )
            .await?;
        session_control.register(client.clone(), opencode_session_id.clone())?;
        session.record(
            task.stage(),
            "opencode_session_created",
            None,
            None,
            Some(format!("server_version={}", server_info.version)),
            Some(format!("opencode_session_id={opencode_session_id}")),
            None,
        );
        eprintln!(
            "[indicator-agent] {} OpenCode session created (session={}, server_version={})",
            task.stage(),
            opencode_session_id,
            server_info.version
        );

        let session_started = Instant::now();
        let (stop_log_monitor, log_monitor_stop) = oneshot::channel();
        let log_monitor = tokio::spawn(monitor_session_log(
            client.clone(),
            opencode_session_id.clone(),
            task,
            session_started,
            log_monitor_stop,
        ));

        let prompt_started = Instant::now();
        eprintln!(
            "[indicator-agent] {} submitting prompt to OpenCode (session={})",
            task.stage(),
            opencode_session_id
        );
        if let Err(error) = client
            .submit_prompt(&opencode_session_id, prompt)
            .await
        {
            eprintln!(
                "[indicator-agent] {} OpenCode prompt submission failed (session={}, elapsed={:.1}s): {error:#}",
                task.stage(),
                opencode_session_id,
                prompt_started.elapsed().as_secs_f64()
            );
            let _ = stop_log_monitor.send(());
            stop_session_log_monitor(log_monitor).await;
            return Err(error);
        }
        eprintln!(
            "[indicator-agent] {} OpenCode prompt submitted (session={}, elapsed={:.1}s)",
            task.stage(),
            opencode_session_id,
            prompt_started.elapsed().as_secs_f64()
        );

        let wait_started = Instant::now();
        eprintln!(
            "[indicator-agent] {} waiting for OpenCode session (session={}, timeout={}s)",
            task.stage(),
            opencode_session_id,
            config.timeout_seconds
        );
        let wait_result = client.wait_for_session(&opencode_session_id).await;
        let _ = stop_log_monitor.send(());
        stop_session_log_monitor(log_monitor).await;
        if let Err(error) = wait_result {
            eprintln!(
                "[indicator-agent] {} OpenCode session wait failed (session={}, elapsed={:.1}s): {error:#}",
                task.stage(),
                opencode_session_id,
                wait_started.elapsed().as_secs_f64()
            );
            return Err(error);
        }
        eprintln!(
            "[indicator-agent] {} OpenCode session became idle (session={}, elapsed={:.1}s)",
            task.stage(),
            opencode_session_id,
            wait_started.elapsed().as_secs_f64()
        );

        eprintln!(
            "[indicator-agent] {} verifying OpenCode session result (session={})",
            task.stage(),
            opencode_session_id
        );
        client.verify_session(&opencode_session_id).await?;
        let generated_files = validate_generated_files(&project_root, &output_directory, task)?;
        eprintln!(
            "[indicator-agent] {} OpenCode output validated (session={}, generated_files={})",
            task.stage(),
            opencode_session_id,
            generated_files.len()
        );
        session_control.clear(&opencode_session_id)?;

        Ok(OpenCodeBuildResult {
            session_id: opencode_session_id,
            server_version: server_info.version,
            generated_files,
        })
    }
    .await;

    if let Some(server) = managed_server
        && let Err(error) = server.stop().await
    {
        if result.is_ok() {
            return Err(error);
        }
        eprintln!("[indicator-agent] {error:#}");
    }

    result
}

fn parse_model_reference(raw: &str) -> Result<ModelReference> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_whitespace) {
        bail!("opencode_server.model must be a model ID in provider/model format");
    }

    let (model_id, variant) = match raw.split_once('#') {
        Some((model_id, variant)) if !variant.is_empty() && !variant.contains('#') => {
            (model_id, Some(variant.to_owned()))
        }
        Some(_) => bail!(
            "opencode_server.model must use provider/model with at most one non-empty #variant"
        ),
        None => (raw, None),
    };
    let Some((provider_id, id)) = model_id.split_once('/') else {
        bail!("opencode_server.model must use provider/model format");
    };
    if provider_id.is_empty() || id.is_empty() {
        bail!("opencode_server.model must include both provider and model IDs");
    }

    Ok(ModelReference {
        id: id.to_owned(),
        provider_id: provider_id.to_owned(),
        variant,
    })
}

fn normalize_server_url(raw: &str, has_password: bool) -> Result<String> {
    let mut url = Url::parse(raw).context("opencode_server.url is not a valid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        bail!("OpenCode server URL must be an HTTP(S) origin without credentials or a path");
    }

    let host = url.host_str().unwrap_or_default();
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    if url.scheme() == "http" && !is_loopback {
        bail!("non-loopback OpenCode servers must use HTTPS");
    }
    if !is_loopback && !has_password {
        bail!("a password is required for a non-loopback OpenCode server");
    }

    url.set_path("");
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn builder_permissions(
    relative_output: &str,
    absolute_output: &str,
    task: OpenCodeTask,
) -> Vec<PermissionRule> {
    if task == OpenCodeTask::QuickEdit {
        let input_relative = format!("{relative_output}/contract.input.ts");
        let input_absolute = format!("{absolute_output}/contract.input.ts");
        let output_relative = format!("{relative_output}/contract.ts");
        let output_absolute = format!("{absolute_output}/contract.ts");
        return vec![
            permission("*", "*", "deny"),
            permission("read", &input_relative, "allow"),
            permission("read", &input_absolute, "allow"),
            permission("read", &output_relative, "allow"),
            permission("read", &output_absolute, "allow"),
            permission(
                "read",
                "open-charts/.agents/skills/open-charts-generator/**",
                "allow",
            ),
            permission("read", "compiler/CustomDrawContext.md", "allow"),
            permission(
                "glob",
                "open-charts/.agents/skills/open-charts-generator/**",
                "allow",
            ),
            permission("glob", "compiler/CustomDrawContext.md", "allow"),
            permission("glob", &format!("{relative_output}/**"), "allow"),
            permission("edit", "*", "deny"),
            permission("edit", &output_relative, "allow"),
            permission("edit", &output_absolute, "allow"),
            permission("shell", "*", "deny"),
            permission("skill", "open-charts-generator", "allow"),
        ];
    }

    let mut rules = vec![
        permission("*", "*", "deny"),
        permission("read", "*", "allow"),
        permission("read", "*.env*", "deny"),
        permission("read", "*.env.example", "allow"),
        permission("glob", "*", "allow"),
        permission("edit", "*", "deny"),
    ];
    let relative_edit = match task {
        OpenCodeTask::SpecBuilder => format!("{relative_output}/**"),
        OpenCodeTask::ContractBuilder | OpenCodeTask::QuickEdit => {
            format!("{relative_output}/contract.ts")
        }
    };
    let absolute_edit = match task {
        OpenCodeTask::SpecBuilder => format!("{absolute_output}/**"),
        OpenCodeTask::ContractBuilder | OpenCodeTask::QuickEdit => {
            format!("{absolute_output}/contract.ts")
        }
    };
    rules.push(permission("edit", &relative_edit, "allow"));
    rules.push(permission("edit", &absolute_edit, "allow"));
    // Keep this explicit: shell access is not needed to write the generated files.
    rules.push(permission("shell", "*", "deny"));
    if matches!(
        task,
        OpenCodeTask::ContractBuilder | OpenCodeTask::QuickEdit
    ) {
        rules.push(permission("skill", "open-charts-generator", "allow"));
    }
    rules
}

fn permission(action: &'static str, resource: &str, effect: &'static str) -> PermissionRule {
    PermissionRule {
        action,
        resource: resource.to_owned(),
        effect,
    }
}

fn generate_server_password() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("could not create an OpenCode server password")?;
    let mut password = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut password, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(password)
}

fn validate_generated_files(
    project_root: &Path,
    output_directory: &Path,
    task: OpenCodeTask,
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    collect_generated_files(output_directory, &mut paths)?;
    match task {
        OpenCodeTask::SpecBuilder => {
            let is_typescript = |path: &Path| {
                matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("ts" | "tsx")
                )
            };
            let has_implementation = paths.iter().any(|path| {
                is_typescript(path)
                    && !path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.ends_with(".test.ts")
                                || name.ends_with(".spec.ts")
                                || name.ends_with(".test.tsx")
                                || name.ends_with(".spec.tsx")
                                || name.ends_with(".d.ts")
                        })
            });
            if !has_implementation {
                bail!("OpenCode finished without generating a TypeScript implementation");
            }
            if !paths
                .iter()
                .any(|path| path == &output_directory.join("visual.ts"))
            {
                bail!("OpenCode finished without generating the required visual.ts module");
            }
            if !paths.iter().any(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.ends_with(".test.ts")
                            || name.ends_with(".spec.ts")
                            || name.ends_with(".test.tsx")
                            || name.ends_with(".spec.tsx")
                    })
            }) {
                bail!("OpenCode finished without generating TypeScript tests");
            }
        }
        OpenCodeTask::ContractBuilder | OpenCodeTask::QuickEdit => {
            if !paths
                .iter()
                .any(|path| path == &output_directory.join("contract.ts"))
            {
                bail!("OpenCode finished without generating the required contract.ts module");
            }
        }
    }

    let mut relative = paths
        .into_iter()
        .map(|path| {
            path.strip_prefix(project_root)
                .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                .context("generated implementation file is outside the project")
        })
        .collect::<Result<Vec<_>>>()?;
    relative.sort();
    Ok(relative)
}

fn collect_generated_files(directory: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)
        .with_context(|| format!("could not inspect {}", directory.display()))?
    {
        let entry = entry.context("could not inspect an implementation directory entry")?;
        let file_type = entry
            .file_type()
            .context("could not inspect a generated implementation entry")?;
        let path = entry.path();
        if file_type.is_symlink() {
            bail!("generated implementation must not contain symbolic links");
        }
        if file_type.is_dir() {
            collect_generated_files(&path, output)?;
        } else if file_type.is_file() {
            if entry
                .metadata()
                .context("could not inspect a generated implementation file")?
                .len()
                == 0
            {
                bail!("generated implementation contains an empty file");
            }
            output.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Body,
        extract::{Path as AxumPath, Query, State},
        http::header,
        response::Response,
        routing::{get, post},
    };
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc};
    use tokio::{
        net::TcpListener,
        sync::{Mutex, Notify},
    };

    type CapturedRequest = Arc<Mutex<Option<(String, Option<String>)>>>;

    #[derive(Clone)]
    struct MockState {
        create_request: Arc<Mutex<Option<Value>>>,
        interrupt_request: CapturedRequest,
        session_log_request: CapturedRequest,
        session_log_requested: Arc<Notify>,
        interrupt_result: bool,
    }

    async fn mock_server_info() -> Json<Value> {
        Json(json!({"version": "test-version", "pid": 1, "urls": [], "paths": {"tmp": "/tmp"}}))
    }

    async fn mock_create_session(
        State(state): State<MockState>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        *state.create_request.lock().await = Some(body);
        Json(json!({"data": {"id": "ses_test"}}))
    }

    async fn mock_prompt(
        AxumPath(_session_id): AxumPath<String>,
        Json(_body): Json<Value>,
    ) -> StatusCode {
        StatusCode::OK
    }

    async fn mock_wait(
        AxumPath(_session_id): AxumPath<String>,
        State(state): State<MockState>,
    ) -> StatusCode {
        if tokio::time::timeout(
            Duration::from_secs(2),
            state.session_log_requested.notified(),
        )
        .await
        .is_ok()
        {
            StatusCode::NO_CONTENT
        } else {
            StatusCode::REQUEST_TIMEOUT
        }
    }

    async fn mock_session_log(
        AxumPath(session_id): AxumPath<String>,
        Query(query): Query<HashMap<String, String>>,
        State(state): State<MockState>,
    ) -> Response<Body> {
        *state.session_log_request.lock().await = Some((session_id, query.get("follow").cloned()));
        state.session_log_requested.notify_one();
        let event = json!({
            "type": "session.step.started",
            "data": {
                "sessionID": "ses_test",
                "assistantMessageID": "msg_test"
            }
        });
        let encoded = serde_json::to_string(&event).unwrap();
        let body = format!(
            "event: message\ndata: {}\n\n",
            serde_json::to_string(&encoded).unwrap()
        );
        Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    }

    async fn mock_session(AxumPath(_session_id): AxumPath<String>) -> Json<Value> {
        Json(json!({"data": {"outcome": "succeeded"}}))
    }

    async fn mock_messages(AxumPath(_session_id): AxumPath<String>) -> Json<Value> {
        Json(json!({
            "data": [{
                "type": "assistant",
                "finish": "stop",
                "content": [{"type": "text", "text": "Implementation complete."}]
            }],
            "cursor": {"next": null, "previous": null}
        }))
    }

    async fn mock_interrupt(
        AxumPath(session_id): AxumPath<String>,
        Query(query): Query<HashMap<String, String>>,
        State(state): State<MockState>,
    ) -> Json<Value> {
        *state.interrupt_request.lock().await = Some((session_id, query.get("resume").cloned()));
        Json(json!({"interrupted": state.interrupt_result}))
    }

    #[tokio::test]
    async fn runs_a_build_session_and_limits_edits_to_the_session_output() {
        let state = MockState {
            create_request: Arc::new(Mutex::new(None)),
            interrupt_request: Arc::new(Mutex::new(None)),
            session_log_request: Arc::new(Mutex::new(None)),
            session_log_requested: Arc::new(Notify::new()),
            interrupt_result: false,
        };
        let app = Router::new()
            .route("/api/info", get(mock_server_info))
            .route("/api/session", post(mock_create_session))
            .route("/api/session/{session_id}/prompt", post(mock_prompt))
            .route(
                "/api/experimental/session/{session_id}/wait",
                post(mock_wait),
            )
            .route(
                "/api/experimental/session/{session_id}/log",
                get(mock_session_log),
            )
            .route("/api/session/{session_id}", get(mock_session))
            .route("/api/session/{session_id}/message", get(mock_messages))
            .route("/api/session/{session_id}/interrupt", post(mock_interrupt))
            .with_state(state.clone());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let project_root = tempfile::tempdir().unwrap();
        let output_directory = project_root.path().join("sessions/run-1/indicator");
        fs::create_dir_all(&output_directory).unwrap();
        fs::write(
            output_directory.join("index.ts"),
            "export const value = 1;\n",
        )
        .unwrap();
        fs::write(
            output_directory.join("index.test.ts"),
            "import test from 'node:test';\n",
        )
        .unwrap();
        fs::write(
            output_directory.join("visual.ts"),
            "export const visual = true;\n",
        )
        .unwrap();
        let config = OpenCodeServerConfig {
            server_url: Some(format!("http://{address}")),
            server_password: None,
            binary: "opencode".to_owned(),
            agent: "build".to_owned(),
            model: "openrouter/anthropic/claude-sonnet#high".to_owned(),
            timeout_seconds: 30,
            startup_timeout_seconds: 5,
        };

        let session_control = OpenCodeSessionControl::default();
        let result = implement_with_opencode(
            &config,
            &SessionLogger::new(),
            &session_control,
            project_root.path(),
            &output_directory,
            "run-1",
            "Implement the indicator.",
        )
        .await
        .unwrap();

        assert_eq!(result.session_id, "ses_test");
        assert_eq!(result.server_version, "test-version");
        assert_eq!(
            result.generated_files,
            [
                "sessions/run-1/indicator/index.test.ts",
                "sessions/run-1/indicator/index.ts",
                "sessions/run-1/indicator/visual.ts"
            ]
        );
        let request = state.create_request.lock().await.clone().unwrap();
        let permissions = request["permissions"].as_array().unwrap();
        assert!(permissions.iter().any(|rule| {
            rule["action"] == "edit"
                && rule["resource"] == "sessions/run-1/indicator/**"
                && rule["effect"] == "allow"
        }));
        assert!(permissions.iter().any(|rule| {
            rule["action"] == "edit" && rule["resource"] == "*" && rule["effect"] == "deny"
        }));
        assert!(permissions.iter().any(|rule| {
            rule["action"] == "shell" && rule["resource"] == "*" && rule["effect"] == "deny"
        }));
        assert!(permissions.iter().any(|rule| {
            rule["action"] == "read" && rule["resource"] == "*.env*" && rule["effect"] == "deny"
        }));
        assert_eq!(request["agent"], "build");
        assert_eq!(
            request["model"],
            json!({
                "id": "anthropic/claude-sonnet",
                "providerID": "openrouter",
                "variant": "high"
            })
        );
        assert_eq!(
            state.session_log_request.lock().await.as_ref(),
            Some(&("ses_test".to_owned(), Some("true".to_owned())))
        );

        fs::write(
            output_directory.join("contract.ts"),
            "export function run(context) { return context; }\n",
        )
        .unwrap();
        let contract_result = compose_contract_with_opencode(
            &config,
            &SessionLogger::new(),
            &session_control,
            project_root.path(),
            &output_directory,
            "run-1",
            "Compose the unified contract.",
        )
        .await
        .unwrap();
        assert_eq!(contract_result.session_id, "ses_test");
        assert!(session_control.active_session.lock().unwrap().is_none());

        let client =
            ApiClient::new(&format!("http://{address}"), None, Duration::from_secs(30)).unwrap();
        session_control
            .register(client, "ses_test".to_owned())
            .unwrap();
        let interrupt = session_control.interrupt_active().await.unwrap().unwrap();
        assert_eq!(interrupt.session_id, "ses_test");
        assert!(!interrupt.interrupted);
        assert_eq!(
            state.interrupt_request.lock().await.as_ref(),
            Some(&("ses_test".to_owned(), Some("false".to_owned())))
        );

        let contract_request = state.create_request.lock().await.clone().unwrap();
        let contract_permissions = contract_request["permissions"].as_array().unwrap();
        assert!(contract_permissions.iter().any(|rule| {
            rule["action"] == "skill"
                && rule["resource"] == "open-charts-generator"
                && rule["effect"] == "allow"
        }));
        assert!(contract_permissions.iter().any(|rule| {
            rule["action"] == "edit"
                && rule["resource"] == "sessions/run-1/indicator/contract.ts"
                && rule["effect"] == "allow"
        }));
        assert!(!contract_permissions.iter().any(|rule| {
            rule["action"] == "edit"
                && rule["resource"] == "sessions/run-1/indicator/**"
                && rule["effect"] == "allow"
        }));
        assert_eq!(contract_request["title"], "Indicator contract run-1");
        server.abort();
    }

    #[test]
    fn parses_opencode_model_references_for_session_creation() {
        let model = parse_model_reference("openrouter/anthropic/claude-sonnet#high").unwrap();
        assert_eq!(
            serde_json::to_value(model).unwrap(),
            json!({
                "id": "anthropic/claude-sonnet",
                "providerID": "openrouter",
                "variant": "high"
            })
        );

        let model = parse_model_reference("opencode/deepseek-v4.1-flash").unwrap();
        assert_eq!(
            serde_json::to_value(model).unwrap(),
            json!({
                "id": "deepseek-v4.1-flash",
                "providerID": "opencode"
            })
        );
    }

    #[test]
    fn decodes_nested_session_log_sse_data_without_exposing_event_content() {
        let event = json!({
            "type": "session.tool.called",
            "data": {
                "name": "read",
                "input": {"path": "/private/file", "token": "do-not-log"}
            }
        });
        let encoded = serde_json::to_string(&event).unwrap();
        let sse = format!(
            "event: message\r\ndata: {}\r\n\r\n",
            serde_json::to_string(&encoded).unwrap()
        );
        let mut decoder = SseFrameDecoder::default();
        let mut frames = Vec::new();
        for chunk in sse.as_bytes().chunks(7) {
            frames.extend(decoder.push(chunk));
        }

        assert_eq!(frames.len(), 1);
        assert_eq!(
            summarize_session_log_frame(&frames[0]),
            Some(("session.tool.called".to_owned(), Some("read".to_owned())))
        );
    }

    #[test]
    fn decodes_the_session_log_envelope_shape() {
        let event = json!({
            "type": "session.step.first-token",
            "data": {
                "sessionID": "ses_test",
                "assistantMessageID": "msg_test"
            }
        });
        let frame = SseFrame {
            event_name: Some("message".to_owned()),
            data: json!({
                "id": "event_test",
                "event": "log",
                "data": serde_json::to_string(&event).unwrap()
            })
            .to_string(),
        };

        assert_eq!(
            summarize_session_log_frame(&frame),
            Some(("session.step.first-token".to_owned(), None))
        );
    }

    #[test]
    fn skips_oversized_sse_events_and_resumes_at_the_next_frame() {
        let oversized = format!("data: {}\n\n", "x".repeat(MAX_SESSION_LOG_EVENT_BYTES));
        let next_event = format!(
            "data: {}\n\n",
            json!({"type": "session.step.ended", "data": {}})
        );
        let mut decoder = SseFrameDecoder::default();
        let mut frames = decoder.push(oversized.as_bytes());
        frames.extend(decoder.push(next_event.as_bytes()));

        assert_eq!(frames.len(), 1);
        assert_eq!(
            summarize_session_log_frame(&frames[0]),
            Some(("session.step.ended".to_owned(), None))
        );
    }

    #[test]
    fn tracks_session_activity_without_exposing_payloads_or_unsafe_names() {
        let frame = SseFrame {
            event_name: Some("session.text.delta".to_owned()),
            data: r#"{"type":"session.text.delta","data":{"text":"sensitive output"}}"#.to_owned(),
        };
        assert_eq!(
            summarize_session_log_frame(&frame),
            Some(("session.text.delta".to_owned(), None))
        );
        assert!(!should_log_session_event("session.text.delta"));

        let frame = SseFrame {
            event_name: None,
            data: r#"{"type":"session.tool.called","data":{"name":"read\nsecret","input":"sensitive"}}"#
                .to_owned(),
        };
        assert_eq!(
            summarize_session_log_frame(&frame),
            Some(("session.tool.called".to_owned(), None))
        );
    }

    #[test]
    fn tracks_other_documented_session_activity_events() {
        for event_type in [
            "session.step.streamed",
            "session.tool.durable",
            "session.tool.input.started",
            "session.reasoning.started",
        ] {
            let frame = SseFrame {
                event_name: None,
                data: json!({"type": event_type, "data": {"text": "private"}}).to_string(),
            };

            assert_eq!(
                summarize_session_log_frame(&frame),
                Some((event_type.to_owned(), None))
            );
            assert!(
                !should_log_session_event(event_type),
                "high-volume event {event_type} should update activity without printing each event"
            );
        }
    }

    #[test]
    fn rejects_invalid_opencode_model_references() {
        for invalid in [
            "",
            "deepseek-v4.1-flash",
            "/model",
            "provider/",
            "provider/model#",
            "provider/model#high#low",
            "provider /model",
        ] {
            assert!(
                parse_model_reference(invalid).is_err(),
                "expected invalid model reference: {invalid}"
            );
        }
    }

    #[test]
    fn requires_loopback_for_http_and_credentials_for_remote_servers() {
        assert!(normalize_server_url("http://127.0.0.1:4096", false).is_ok());
        assert!(normalize_server_url("http://example.com:4096", true).is_err());
        assert!(normalize_server_url("https://example.com:4096", false).is_err());
        assert!(normalize_server_url("https://example.com:4096", true).is_ok());
    }

    #[test]
    fn requires_typescript_implementation_visual_module_and_test_files() {
        let project_root = tempfile::tempdir().unwrap();
        let output_directory = project_root.path().join("indicator");
        fs::create_dir_all(&output_directory).unwrap();
        fs::write(output_directory.join("README.md"), "No implementation").unwrap();
        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::SpecBuilder
            )
            .is_err()
        );

        fs::write(output_directory.join("index.ts"), "export {};\n").unwrap();
        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::SpecBuilder
            )
            .is_err()
        );
        fs::write(
            output_directory.join("index.test.ts"),
            "import test from 'node:test';\n",
        )
        .unwrap();
        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::SpecBuilder
            )
            .is_err()
        );
        fs::write(
            output_directory.join("visual.ts"),
            "export const visual = true;\n",
        )
        .unwrap();
        assert_eq!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::SpecBuilder
            )
            .unwrap(),
            [
                "indicator/README.md",
                "indicator/index.test.ts",
                "indicator/index.ts",
                "indicator/visual.ts"
            ]
        );
    }

    #[test]
    fn rejects_an_empty_generated_file() {
        let project_root = tempfile::tempdir().unwrap();
        let output_directory = project_root.path().join("indicator");
        fs::create_dir_all(&output_directory).unwrap();
        fs::write(output_directory.join("index.ts"), "").unwrap();

        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::SpecBuilder
            )
            .is_err()
        );
    }

    #[test]
    fn contract_builder_requires_contract_file_and_grants_only_its_skill() {
        let project_root = tempfile::tempdir().unwrap();
        let output_directory = project_root.path().join("indicator");
        fs::create_dir_all(&output_directory).unwrap();
        fs::write(output_directory.join("index.ts"), "export {};\n").unwrap();
        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::ContractBuilder
            )
            .is_err()
        );

        fs::write(
            output_directory.join("contract.ts"),
            "export function run(context) { return context; }\n",
        )
        .unwrap();
        assert!(
            validate_generated_files(
                project_root.path(),
                &output_directory,
                OpenCodeTask::ContractBuilder
            )
            .is_ok()
        );

        let spec_builder_permissions =
            builder_permissions("indicator", "/tmp/indicator", OpenCodeTask::SpecBuilder);
        assert!(
            !spec_builder_permissions
                .iter()
                .any(|rule| { rule.action == "skill" && rule.resource == "open-charts-generator" })
        );
        let contract_builder_permissions =
            builder_permissions("indicator", "/tmp/indicator", OpenCodeTask::ContractBuilder);
        assert!(contract_builder_permissions.iter().any(|rule| {
            rule.action == "skill"
                && rule.resource == "open-charts-generator"
                && rule.effect == "allow"
        }));
        assert!(contract_builder_permissions.iter().any(|rule| {
            rule.action == "edit"
                && rule.resource == "indicator/contract.ts"
                && rule.effect == "allow"
        }));
        assert!(!contract_builder_permissions.iter().any(|rule| {
            rule.action == "edit" && rule.resource == "indicator/**" && rule.effect == "allow"
        }));

        let quick_edit_permissions =
            builder_permissions("indicator", "/tmp/indicator", OpenCodeTask::QuickEdit);
        assert!(quick_edit_permissions.iter().any(|rule| {
            rule.action == "read"
                && rule.resource == "indicator/contract.input.ts"
                && rule.effect == "allow"
        }));
        assert!(quick_edit_permissions.iter().any(|rule| {
            rule.action == "edit"
                && rule.resource == "indicator/contract.ts"
                && rule.effect == "allow"
        }));
        assert!(!quick_edit_permissions.iter().any(|rule| {
            rule.action == "edit"
                && rule.resource == "indicator/contract.input.ts"
                && rule.effect == "allow"
        }));
        assert!(quick_edit_permissions.iter().any(|rule| {
            rule.action == "shell" && rule.resource == "*" && rule.effect == "deny"
        }));
        assert!(quick_edit_permissions.iter().any(|rule| {
            rule.action == "read"
                && rule.resource == "open-charts/.agents/skills/open-charts-generator/**"
                && rule.effect == "allow"
        }));
        assert!(quick_edit_permissions.iter().any(|rule| {
            rule.action == "read"
                && rule.resource == "compiler/CustomDrawContext.md"
                && rule.effect == "allow"
        }));
    }
}
