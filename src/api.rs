use crate::config::Config;
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::TcpListener,
    process::Command,
};
use tower_http::{
    cors::{Any, CorsLayer},
    services::ServeDir,
};

const API_ADDRESS: &str = "127.0.0.1:3001";
const INTERNAL_PROMPT_MODE: &str = "__run_prompt";
const MAX_PROMPT_CHARACTERS: usize = 12_000;

#[derive(Clone)]
struct ApiState {
    sessions_dir: PathBuf,
    zod_dir: PathBuf,
}

#[derive(Deserialize)]
struct GenerateRequest {
    prompt: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerateResponse {
    message: String,
    preview_url: Option<String>,
    visualization_instructions: Option<Value>,
}

pub(crate) async fn serve() -> Result<()> {
    let config = Config::from_env().context("could not load agent configuration")?;
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output_dir = if config.output_dir.is_absolute() {
        config.output_dir.clone()
    } else {
        repo_root.join(&config.output_dir)
    };

    let static_assets = Router::new()
        .nest_service("/generated_indicators", ServeDir::new(output_dir.clone()))
        .nest_service("/open-charts", ServeDir::new(repo_root.join("open-charts")))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([Method::GET, Method::HEAD, Method::POST, Method::OPTIONS])
                .allow_headers(Any),
        );
    let app = Router::new()
        .route("/api/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/chat", post(generate_indicator))
        .route("/api/runtime/zod/{*asset_path}", get(runtime_zod_asset))
        .route(
            "/sessions/{session_id}/indicator",
            get(session_preview_index),
        )
        .route(
            "/sessions/{session_id}/indicator/{*asset_path}",
            get(session_preview_asset),
        )
        .merge(static_assets)
        .with_state(ApiState {
            sessions_dir: repo_root.join("sessions"),
            zod_dir: repo_root.join("ui/node_modules/zod"),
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
    State(state): State<ApiState>,
    Json(request): Json<GenerateRequest>,
) -> Result<Json<GenerateResponse>, (StatusCode, Json<GenerateResponse>)> {
    let prompt = request.prompt.trim();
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
    eprintln!(
        "[indicator-agent] UI request received ({} characters)",
        prompt.chars().count()
    );

    let executable = std::env::current_exe().map_err(|error| {
        eprintln!("[indicator-agent] could not locate the agent executable: {error}");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator agent could not be started.",
        )
    })?;
    let mut child = Command::new(executable)
        .arg(INTERNAL_PROMPT_MODE)
        .arg(prompt)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::null())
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
            preview_url: None,
            visualization_instructions: None,
        }));
    }

    let session_id = session_id_from_stdout(&stdout).ok_or_else(|| {
        eprintln!("[indicator-agent] successful UI generation did not report a valid session id");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator was generated, but its session could not be located.",
        )
    })?;
    let preview_url = preview_url_from_stdout(&stdout).ok_or_else(|| {
        eprintln!("[indicator-agent] successful UI generation did not report a valid preview path");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator was generated, but its preview could not be located.",
        )
    })?;
    let instructions_path = state
        .sessions_dir
        .join(&session_id)
        .join("indicator/visualization.json");
    let visualization_instructions = match tokio::fs::read(instructions_path).await {
        Ok(contents) => serde_json::from_slice(&contents).ok(),
        Err(error) => {
            eprintln!("[indicator-agent] visualization instructions were not available: {error}");
            None
        }
    };

    eprintln!("[indicator-agent] UI request completed successfully");
    Ok(Json(GenerateResponse {
        message: "Indicator generated and validated.".to_owned(),
        preview_url: Some(preview_url),
        visualization_instructions,
    }))
}

fn api_error(status: StatusCode, message: &str) -> (StatusCode, Json<GenerateResponse>) {
    (
        status,
        Json(GenerateResponse {
            message: message.to_owned(),
            preview_url: None,
            visualization_instructions: None,
        }),
    )
}

async fn runtime_zod_asset(
    State(state): State<ApiState>,
    AxumPath(asset_path): AxumPath<String>,
) -> Result<Response, StatusCode> {
    if !valid_zod_module_path(&asset_path) {
        return Err(StatusCode::NOT_FOUND);
    }

    let contents = tokio::fs::read(state.zod_dir.join(&asset_path))
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        Body::from(contents),
    )
        .into_response())
}

async fn session_preview_index(
    AxumPath(session_id): AxumPath<String>,
) -> Result<Redirect, StatusCode> {
    if !valid_session_id(&session_id) {
        return Err(StatusCode::NOT_FOUND);
    }

    Ok(Redirect::temporary(&format!(
        "/sessions/{session_id}/indicator/index.html"
    )))
}

async fn session_preview_asset(
    State(state): State<ApiState>,
    AxumPath((session_id, asset_path)): AxumPath<(String, String)>,
) -> Result<Response, StatusCode> {
    if !valid_session_id(&session_id) || !valid_preview_asset_path(&asset_path) {
        return Err(StatusCode::NOT_FOUND);
    }

    let path = state
        .sessions_dir
        .join(session_id)
        .join("indicator")
        .join(&asset_path);
    let contents = match tokio::fs::read(path).await {
        Ok(contents) => contents,
        Err(_) => {
            let Some(zod_asset) = asset_path.strip_prefix("node_modules/zod/") else {
                return Err(StatusCode::NOT_FOUND);
            };
            tokio::fs::read(state.zod_dir.join(zod_asset))
                .await
                .map_err(|_| StatusCode::NOT_FOUND)?
        }
    };
    let content_type = match Path::new(&asset_path)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    };

    Ok(([(header::CONTENT_TYPE, content_type)], Body::from(contents)).into_response())
}

fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn valid_preview_asset_path(asset_path: &str) -> bool {
    if asset_path == "index.html" {
        return true;
    }

    if let Some(slug) = asset_path.strip_suffix(".js")
        && !slug.contains('/')
    {
        return valid_indicator_slug(slug);
    }

    let Some(zod_path) = asset_path.strip_prefix("node_modules/zod/") else {
        return false;
    };
    !zod_path.is_empty()
        && zod_path.split('/').all(|component| {
            !component.is_empty()
                && component != "."
                && component != ".."
                && component
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
}

fn valid_zod_module_path(asset_path: &str) -> bool {
    matches!(
        Path::new(asset_path)
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("js" | "mjs")
    ) && asset_path.split('/').all(|component| {
        !component.is_empty()
            && component != "."
            && component != ".."
            && component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    })
}

fn valid_indicator_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn rejection_message(stdout: &str) -> Option<&str> {
    stdout.lines().find_map(|line| {
        line.strip_prefix("Request rejected:")
            .map(str::trim)
            .filter(|message| !message.is_empty())
    })
}

fn preview_url_from_stdout(stdout: &str) -> Option<String> {
    let session_id = session_id_from_stdout(stdout)?;
    let path = stdout.lines().find_map(|line| {
        line.strip_prefix("Preview:")
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    })?;
    let expected_path = PathBuf::from("sessions")
        .join(&session_id)
        .join("indicator")
        .join("index.html");
    if path != expected_path {
        return None;
    }

    Some(format!("/sessions/{session_id}/indicator"))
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
    fn extracts_the_generated_html_preview_path() {
        let stdout = "Indicator generated.\nPreview: sessions/12345-42-0000/indicator/index.html\nSession: 12345-42-0000\n";

        assert_eq!(
            preview_url_from_stdout(stdout),
            Some("/sessions/12345-42-0000/indicator".to_owned())
        );
    }

    #[test]
    fn does_not_expose_paths_outside_the_generated_indicator_directory() {
        let stdout =
            "Preview: sessions/12345-42-0000/indicator/../session.json\nSession: 12345-42-0000\n";

        assert_eq!(preview_url_from_stdout(stdout), None);
    }

    #[test]
    fn requires_a_valid_session_id_for_preview_links() {
        let stdout =
            "Preview: sessions/../session.json/indicator/index.html\nSession: ../session.json\n";

        assert_eq!(preview_url_from_stdout(stdout), None);
    }

    #[test]
    fn does_not_accept_previews_outside_the_session_indicator_directory() {
        let stdout = "Preview: sessions/indicator/rsi/index.html\nSession: 12345-42-0000\n";

        assert_eq!(preview_url_from_stdout(stdout), None);
    }

    #[test]
    fn preview_assets_are_limited_to_the_indicator_and_zod_runtime() {
        assert!(valid_preview_asset_path("index.html"));
        assert!(valid_preview_asset_path("my_rsi.js"));
        assert!(valid_preview_asset_path("node_modules/zod/v3/external.js"));
        assert!(!valid_preview_asset_path("../session.json"));
        assert!(!valid_preview_asset_path("session.json"));
        assert!(!valid_preview_asset_path("node_modules/other/index.js"));
        assert!(!valid_preview_asset_path(
            "node_modules/zod/../../session.json"
        ));
    }

    #[test]
    fn zod_runtime_assets_are_limited_to_javascript_modules() {
        assert!(valid_zod_module_path("index.js"));
        assert!(valid_zod_module_path("v3/external.js"));
        assert!(valid_zod_module_path("v4/core/index.mjs"));
        assert!(!valid_zod_module_path("../session.json"));
        assert!(!valid_zod_module_path("v3/../../session.json"));
        assert!(!valid_zod_module_path("package.json"));
    }

    #[test]
    fn finds_agent_rejections() {
        assert_eq!(
            rejection_message("Request rejected: missing details\nSession: test"),
            Some("missing details")
        );
    }
}
