use crate::config::Config;
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::State,
    http::{Method, StatusCode},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Component, Path, PathBuf},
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
    output_dir: PathBuf,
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
        .merge(static_assets)
        .with_state(ApiState {
            output_dir: config.output_dir,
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
        }));
    }

    let preview_url = preview_url_from_stdout(&stdout, &state.output_dir).ok_or_else(|| {
        eprintln!("[indicator-agent] successful UI generation did not report a valid preview path");
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The indicator was generated, but its preview could not be located.",
        )
    })?;

    eprintln!("[indicator-agent] UI request completed successfully");
    Ok(Json(GenerateResponse {
        message: "Indicator generated and validated.".to_owned(),
        preview_url: Some(preview_url),
    }))
}

fn api_error(status: StatusCode, message: &str) -> (StatusCode, Json<GenerateResponse>) {
    (
        status,
        Json(GenerateResponse {
            message: message.to_owned(),
            preview_url: None,
        }),
    )
}

fn rejection_message(stdout: &str) -> Option<&str> {
    stdout.lines().find_map(|line| {
        line.strip_prefix("Solicitud rechazada:")
            .map(str::trim)
            .filter(|message| !message.is_empty())
    })
}

fn preview_url_from_stdout(stdout: &str, output_dir: &Path) -> Option<String> {
    let path = stdout.lines().find_map(|line| {
        line.strip_prefix("Vista:")
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    })?;
    let relative_path = path.strip_prefix(output_dir).ok()?;
    let mut components = relative_path.components();
    let Component::Normal(slug) = components.next()? else {
        return None;
    };
    if components.next()? != Component::Normal("index.html".as_ref()) || components.next().is_some()
    {
        return None;
    }

    let slug = slug.to_str()?;
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return None;
    }

    Some(format!("/generated_indicators/{slug}/index.html"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_generated_html_preview_path() {
        let stdout = "Indicator generated.\nVista: generated_indicators/my_rsi/index.html\n";

        assert_eq!(
            preview_url_from_stdout(stdout, Path::new("generated_indicators")),
            Some("/generated_indicators/my_rsi/index.html".to_owned())
        );
    }

    #[test]
    fn does_not_expose_paths_outside_the_generated_indicator_directory() {
        let stdout = "Vista: generated_indicators/../sessions/session.json\n";

        assert_eq!(
            preview_url_from_stdout(stdout, Path::new("generated_indicators")),
            None
        );
    }

    #[test]
    fn finds_agent_rejections() {
        assert_eq!(
            rejection_message("Solicitud rechazada: missing details\nSesión: test"),
            Some("missing details")
        );
    }
}
