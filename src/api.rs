use crate::config::Config;
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use std::{convert::Infallible, io::Write, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    sync::mpsc,
};

const API_ADDRESS: &str = "127.0.0.1:3001";
const INTERNAL_CHAT_MODE: &str = "__run_chat";
const MAX_PROMPT_CHARACTERS: usize = 12_000;
const MAX_CONVERSATION_CHARACTERS: usize = 60_000;
const MAX_CONVERSATION_MESSAGES: usize = 100;

#[derive(Clone)]
struct ApiState {
    sessions_dir: PathBuf,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MessageRole {
    User,
    Assistant,
}

impl MessageRole {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ConversationMessage {
    pub(crate) role: MessageRole,
    pub(crate) content: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct GenerateRequest {
    pub(crate) messages: Vec<ConversationMessage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerateResponse {
    message: String,
    session_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum UiEvent {
    Progress {
        stage: UiProgressStage,
        status: UiProgressStatus,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        attempt: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_attempts: Option<usize>,
    },
    Completed {
        message: String,
        session_id: String,
        source: Option<String>,
        contract_path: String,
    },
    SpecificationCreated {
        message: String,
        session_id: String,
        path: String,
        specification: String,
    },
    Blocked {
        message: String,
        session_id: String,
    },
    Rejected {
        message: String,
        session_id: String,
    },
    Error {
        message: String,
        session_id: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UiProgressStage {
    Preparing,
    RequestReview,
    SourceTranslation,
    Specification,
    MemoryLookup,
    Implementation,
    ContractComposition,
    ContractValidation,
    MemoryStorage,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UiProgressStatus {
    Started,
    Updated,
    Completed,
    Failed,
}

impl UiEvent {
    fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. }
                | Self::Blocked { .. }
                | Self::Rejected { .. }
                | Self::Error { .. }
        )
    }
}

pub(crate) fn emit_ui_event(event: &UiEvent) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, event)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

pub(crate) fn report_ui_progress(
    enabled: bool,
    stage: UiProgressStage,
    status: UiProgressStatus,
    message: impl Into<String>,
    attempt: Option<usize>,
    max_attempts: Option<usize>,
) {
    if enabled
        && let Err(error) = emit_ui_event(&UiEvent::Progress {
            stage,
            status,
            message: message.into(),
            attempt,
            max_attempts,
        })
    {
        eprintln!("[indicator-agent] could not write UI progress event: {error:#}");
    }
}

pub(crate) async fn serve() -> Result<()> {
    let config = Config::from_env().context("could not load agent configuration")?;
    let summary = format!(
        "{}\n{}",
        config.summary(),
        crate::connectors::chat_configuration_summary(&config.chat)
    );
    eprintln!(
        "[indicator-agent] current agent configuration:\n{}",
        summary
    );
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    let app = Router::new()
        .route("/api/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/chat", post(generate_indicator))
        .route(
            "/sessions/{session_id}/timeline.html",
            get(session_timeline),
        )
        .with_state(ApiState {
            sessions_dir: repo_root.join("sessions"),
        });

    let listener = TcpListener::bind(API_ADDRESS)
        .await
        .with_context(|| format!("could not bind the agent API to {API_ADDRESS}"))?;
    eprintln!("[indicator-agent] UI API listening at http://{API_ADDRESS}");
    axum::serve(listener, app)
        .await
        .context("agent API server stopped unexpectedly")
}

async fn generate_indicator(
    Json(request): Json<GenerateRequest>,
) -> Result<Response, (StatusCode, Json<GenerateResponse>)> {
    if request.messages.is_empty() || request.messages.len() > MAX_CONVERSATION_MESSAGES {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "The conversation must contain between 1 and 100 messages.",
        ));
    }

    let Some(current_message) = request.messages.last() else {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Enter an indicator request to continue.",
        ));
    };
    if current_message.role != MessageRole::User {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "The latest conversation message must be from the user.",
        ));
    }

    let prompt = current_message.content.trim();
    if prompt.is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Enter an indicator request to continue.",
        ));
    }
    if prompt.chars().count() > MAX_PROMPT_CHARACTERS {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The request is too long. Keep it under 12,000 characters.",
        ));
    }
    let conversation_characters = request
        .messages
        .iter()
        .map(|message| message.content.chars().count())
        .sum::<usize>();
    if conversation_characters > MAX_CONVERSATION_CHARACTERS {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The conversation is too long. Start a new chat or remove older messages.",
        ));
    }
    eprintln!(
        "[indicator-agent] UI request received ({} messages, {} characters)",
        request.messages.len(),
        conversation_characters
    );

    let serialized_request = serde_json::to_string(&request).map_err(|error| {
        eprintln!("[indicator-agent] could not serialize the conversation: {error}");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The conversation could not be prepared for the indicator agent.",
        )
    })?;
    let executable = std::env::current_exe().map_err(|error| {
        eprintln!("[indicator-agent] could not locate the agent executable: {error}");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator agent could not be started.",
        )
    })?;
    let mut child = Command::new(executable)
        .arg(INTERNAL_CHAT_MODE)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            eprintln!("[indicator-agent] could not run the indicator agent: {error}");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The indicator agent could not be started.",
            )
        })?;

    let mut stdin = child.stdin.take().expect("child stdin is piped");
    if let Err(error) = stdin.write_all(serialized_request.as_bytes()).await {
        let _ = child.start_kill();
        eprintln!("[indicator-agent] could not send conversation to agent: {error}");
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The conversation could not be sent to the indicator agent.",
        ));
    }
    drop(stdin);

    let stdout = child.stdout.take().expect("child stdout is piped");
    let mut stderr = BufReader::new(child.stderr.take().expect("child stderr is piped"));
    let (sender, receiver) = mpsc::channel::<Event>(32);
    let stdout_sender = sender.clone();
    let stdout_task = tokio::spawn(async move {
        let mut stdout = BufReader::new(stdout);
        let mut line = String::new();
        let mut terminal_seen = false;
        loop {
            line.clear();
            match stdout.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    eprintln!("[indicator-agent] could not read agent event: {error}");
                    break;
                }
            }

            match serde_json::from_str::<UiEvent>(line.trim()) {
                Ok(agent_event) => {
                    terminal_seen |= agent_event.is_terminal();
                    match Event::default().json_data(agent_event) {
                        Ok(event) => {
                            if stdout_sender.send(event).await.is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            eprintln!("[indicator-agent] could not encode SSE event: {error}");
                        }
                    }
                }
                Err(error) => {
                    eprintln!(
                        "[indicator-agent] ignoring invalid child event ({error}); line={} characters",
                        line.trim().chars().count()
                    );
                }
            }
        }
        terminal_seen
    });
    let stderr_task = tokio::spawn(async move {
        let mut line = Vec::new();
        while stderr.read_until(b'\n', &mut line).await? != 0 {
            eprint!("{}", String::from_utf8_lossy(&line));
            line.clear();
        }
        Ok::<(), std::io::Error>(())
    });

    let task_sender = sender.clone();
    tokio::spawn(async move {
        let status = tokio::select! {
            status = child.wait() => status,
            _ = task_sender.closed() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return;
            }
        };
        let terminal_seen = match stdout_task.await {
            Ok(result) => result,
            Err(error) => {
                eprintln!("[indicator-agent] could not collect agent events: {error}");
                false
            }
        };
        if let Err(error) = stderr_task.await {
            eprintln!("[indicator-agent] could not relay agent logs: {error}");
        }

        if should_emit_missing_result_error(terminal_seen) {
            let message = match status {
                Ok(status) if status.success() => {
                    "The agent ended without a final result.".to_owned()
                }
                Ok(status) => {
                    format!("Indicator workflow failed ({status}). Check the agent logs.")
                }
                Err(error) => format!("The indicator agent stopped unexpectedly: {error}"),
            };
            if let Ok(event) = Event::default().json_data(UiEvent::Error {
                message,
                session_id: None,
            }) {
                let _ = task_sender.send(event).await;
            }
        }
    });

    let event_stream = stream::unfold(receiver, |mut receiver| async move {
        receiver
            .recv()
            .await
            .map(|event| (Ok::<Event, Infallible>(event), receiver))
    });
    Ok(Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("working"),
        )
        .into_response())
}

fn should_emit_missing_result_error(terminal_seen: bool) -> bool {
    !terminal_seen
}

fn api_error(status: StatusCode, message: &str) -> (StatusCode, Json<GenerateResponse>) {
    (
        status,
        Json(GenerateResponse {
            message: message.to_owned(),
            session_id: None,
        }),
    )
}

async fn session_timeline(
    State(state): State<ApiState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Response, StatusCode> {
    if !valid_session_id(&session_id) {
        return Err(StatusCode::NOT_FOUND);
    }

    let contents = tokio::fs::read(state.sessions_dir.join(session_id).join("timeline.html"))
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        Body::from(contents),
    )
        .into_response())
}

fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_messages_preserve_their_roles() {
        let request: GenerateRequest = serde_json::from_str(
            r#"{"messages":[{"role":"user","content":"first"},{"role":"assistant","content":"reply"},{"role":"user","content":"follow-up"}]}"#,
        )
        .unwrap();

        assert_eq!(request.messages[0].role.as_str(), "user");
        assert_eq!(request.messages[1].role.as_str(), "assistant");
        assert_eq!(request.messages[2].content, "follow-up");
    }

    #[test]
    fn ui_events_are_tagged_for_sse_streaming() {
        let event = UiEvent::Completed {
            message: "Done".to_owned(),
            session_id: "test-session".to_owned(),
            source: Some("export function calculate() {}".to_owned()),
            contract_path: "sessions/test-session/indicator/contract.ts".to_owned(),
        };
        let encoded = serde_json::to_string(&event).unwrap();
        assert!(encoded.starts_with(r#"{"type":"completed""#));
        assert!(event.is_terminal());
        let progress = serde_json::to_value(UiEvent::Progress {
            stage: UiProgressStage::RequestReview,
            status: UiProgressStatus::Started,
            message: "Checking the indicator request…".to_owned(),
            attempt: Some(1),
            max_attempts: Some(2),
        })
        .unwrap();
        assert_eq!(progress["type"], "progress");
        assert_eq!(progress["stage"], "request_review");
        assert_eq!(progress["status"], "started");
        assert_eq!(progress["attempt"], 1);
        assert_eq!(progress["max_attempts"], 2);
        assert!(
            !UiEvent::SpecificationCreated {
                message: "Specification saved.".to_owned(),
                session_id: "test-session".to_owned(),
                path: "sessions/test-session/spec.md".to_owned(),
                specification: "# RSI".to_owned(),
            }
            .is_terminal()
        );
        assert!(
            !UiEvent::Progress {
                stage: UiProgressStage::Implementation,
                status: UiProgressStatus::Started,
                message: "Working".to_owned(),
                attempt: None,
                max_attempts: None,
            }
            .is_terminal()
        );
        assert!(!should_emit_missing_result_error(true));
        assert!(should_emit_missing_result_error(false));
    }
}
