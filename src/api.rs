use crate::config::Config;
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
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
) -> Result<Json<GenerateResponse>, (StatusCode, Json<GenerateResponse>)> {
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

    let mut stdout = child.stdout.take().expect("child stdout is piped");
    let mut stderr = BufReader::new(child.stderr.take().expect("child stderr is piped"));
    let stdout_task = tokio::spawn(async move {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).await.map(|_| output)
    });
    let stderr_task = tokio::spawn(async move {
        let mut line = Vec::new();
        while stderr.read_until(b'\n', &mut line).await? != 0 {
            eprint!("{}", String::from_utf8_lossy(&line));
            line.clear();
        }
        Ok::<(), std::io::Error>(())
    });

    let status = child.wait().await.map_err(|error| {
        eprintln!("[indicator-agent] could not wait for the indicator agent: {error}");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator agent stopped unexpectedly.",
        )
    })?;
    let stdout = stdout_task
        .await
        .map_err(|error| {
            eprintln!("[indicator-agent] could not collect agent output: {error}");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The indicator agent output could not be read.",
            )
        })?
        .map_err(|error| {
            eprintln!("[indicator-agent] could not read agent output: {error}");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The indicator agent output could not be read.",
            )
        })?;
    stderr_task
        .await
        .map_err(|error| {
            eprintln!("[indicator-agent] could not relay agent logs: {error}");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The indicator agent logs could not be read.",
            )
        })?
        .map_err(|error| {
            eprintln!("[indicator-agent] could not read agent logs: {error}");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The indicator agent logs could not be read.",
            )
        })?;

    let stdout = String::from_utf8_lossy(&stdout);
    for line in stdout.lines() {
        println!("{line}");
    }

    if !status.success() {
        eprintln!("[indicator-agent] UI generation failed ({status})");
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Indicator generation failed. Check the agent logs and try again.",
        ));
    }

    if let Some(reason) = rejection_message(&stdout) {
        eprintln!("[indicator-agent] UI request rejected");
        return Ok(Json(GenerateResponse {
            message: reason.to_owned(),
            session_id: session_id_from_stdout(&stdout),
        }));
    }

    let session_id = session_id_from_stdout(&stdout).ok_or_else(|| {
        eprintln!("[indicator-agent] successful UI generation did not report a valid session id");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator was generated, but its session could not be located.",
        )
    })?;

    eprintln!("[indicator-agent] UI request completed successfully");
    Ok(Json(GenerateResponse {
        message: "Indicator generated and validated.".to_owned(),
        session_id: Some(session_id),
    }))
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

fn rejection_message(stdout: &str) -> Option<&str> {
    stdout.lines().find_map(|line| {
        line.strip_prefix("Request rejected:")
            .map(str::trim)
            .filter(|message| !message.is_empty())
    })
}

fn session_id_from_stdout(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        line.strip_prefix("Session:")
            .map(str::trim)
            .filter(|session_id| valid_session_id(session_id))
            .map(str::to_owned)
    })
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
    fn finds_agent_rejections() {
        assert_eq!(
            rejection_message("Request rejected: missing details\nSession: test"),
            Some("missing details")
        );
    }
}
