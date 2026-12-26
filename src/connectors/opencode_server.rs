use crate::{config::OpenCodeServerConfig, session::SessionLogger};
use anyhow::{Context, Result, bail};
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
    time::{Instant, sleep},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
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
}

impl OpenCodeTask {
    fn stage(self) -> &'static str {
        match self {
            Self::SpecBuilder => "specBuilder",
            Self::ContractBuilder => "contractBuilder",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::SpecBuilder => "implementation",
            Self::ContractBuilder => "contract",
        }
    }
}

#[derive(Clone)]
struct ApiClient {
    client: Client,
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
        Ok(Self {
            client,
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
        let server_info = if let Some(server) = managed_server.as_mut() {
            client
                .wait_until_ready(&mut server.child, startup_timeout)
                .await?
        } else {
            client.server_info().await?
        };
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
        client.submit_prompt(&opencode_session_id, prompt).await?;
        client.wait_for_session(&opencode_session_id).await?;
        client.verify_session(&opencode_session_id).await?;
        let generated_files = validate_generated_files(&project_root, &output_directory, task)?;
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
        OpenCodeTask::ContractBuilder => format!("{relative_output}/contract.ts"),
    };
    let absolute_edit = match task {
        OpenCodeTask::SpecBuilder => format!("{absolute_output}/**"),
        OpenCodeTask::ContractBuilder => format!("{absolute_output}/contract.ts"),
    };
    rules.push(permission("edit", &relative_edit, "allow"));
    rules.push(permission("edit", &absolute_edit, "allow"));
    // Keep this explicit: shell access is not needed to write the generated files.
    rules.push(permission("shell", "*", "deny"));
    if task == OpenCodeTask::ContractBuilder {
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
        OpenCodeTask::ContractBuilder => {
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
        extract::{Path as AxumPath, Query, State},
        routing::{get, post},
    };
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc};
    use tokio::{net::TcpListener, sync::Mutex};

    #[derive(Clone)]
    struct MockState {
        create_request: Arc<Mutex<Option<Value>>>,
        interrupt_request: Arc<Mutex<Option<(String, Option<String>)>>>,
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

    async fn mock_wait(AxumPath(_session_id): AxumPath<String>) -> StatusCode {
        StatusCode::NO_CONTENT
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
    }
}
