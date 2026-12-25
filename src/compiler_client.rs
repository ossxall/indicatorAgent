use crate::session::SessionLogger;
use anyhow::Result;
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const COMPILER_TIMEOUT: Duration = Duration::from_secs(90);
const BUILD_TIMEOUT: Duration = Duration::from_secs(180);

pub(crate) async fn validate_calculation(
    source: &str,
    stage: &str,
    session: &SessionLogger,
) -> Result<(), String> {
    let compiler_dir = compiler_directory();
    ensure_open_charts_built(&compiler_dir, stage, session).await?;
    let response = invoke_compiler(
        &compiler_dir,
        "compile-calculation-stdin.ts",
        source,
        stage,
        session,
    )
    .await?;
    check_response(response, stage, session)
}

pub(crate) async fn validate_contract(
    source: &str,
    stage: &str,
    session: &SessionLogger,
) -> Result<(), String> {
    let compiler_dir = compiler_directory();
    ensure_open_charts_built(&compiler_dir, stage, session).await?;
    let response =
        invoke_compiler(&compiler_dir, "compile-stdin.ts", source, stage, session).await?;
    check_response(response, stage, session)
}

fn compiler_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("compiler")
}

async fn ensure_open_charts_built(
    compiler_dir: &Path,
    stage: &str,
    session: &SessionLogger,
) -> Result<(), String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let charts_dist = repository.join("open-charts/dist/index.js");
    if charts_dist.is_file() {
        return Ok(());
    }

    let charts_dir = repository.join("open-charts");
    let charts_dir_string = charts_dir.to_string_lossy().into_owned();
    let command_label = "npm --prefix open-charts run build";
    let started = Instant::now();
    session.record(
        format!("{stage}/compiler"),
        "open_charts_build_started",
        None,
        None,
        Some(command_label.to_owned()),
        None,
        None,
    );
    let output = run_command(
        "npm",
        &["--prefix", &charts_dir_string, "run", "build"],
        compiler_dir,
        BUILD_TIMEOUT,
    )
    .await
    .map_err(|error| {
        session.record(
            format!("{stage}/compiler"),
            "open_charts_build_failed",
            None,
            Some(started.elapsed()),
            Some(command_label.to_owned()),
            None,
            Some(error.clone()),
        );
        error
    })?;
    if !output.success {
        session.record(
            format!("{stage}/compiler"),
            "open_charts_build_failed",
            None,
            Some(started.elapsed()),
            Some(command_label.to_owned()),
            Some(output.output.clone()),
            Some("open-charts build failed".to_owned()),
        );
        return Err(format!(
            "could not build open-charts for contract validation:\n{}",
            bounded(&output.output, 8_000)
        ));
    }
    session.record(
        format!("{stage}/compiler"),
        "open_charts_build_passed",
        None,
        Some(started.elapsed()),
        Some(command_label.to_owned()),
        None,
        None,
    );
    Ok(())
}

async fn invoke_compiler(
    compiler_dir: &Path,
    entry_point: &str,
    source: &str,
    stage: &str,
    session: &SessionLogger,
) -> Result<Value, String> {
    let command_label = format!("node --import tsx {entry_point}");
    let started = Instant::now();
    session.record(
        format!("{stage}/compiler"),
        "started",
        None,
        None,
        Some(command_label.clone()),
        Some(format!("source={} characters", source.chars().count())),
        None,
    );
    let mut command = Command::new("node");
    command
        .args(["--import", "tsx", entry_point])
        .current_dir(compiler_dir)
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("HOME", compiler_dir)
        .env("TMPDIR", compiler_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start the {stage} compiler: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "could not open compiler input".to_owned())?;
    stdin
        .write_all(source.as_bytes())
        .await
        .map_err(|error| format!("could not send source to the {stage} compiler: {error}"))?;
    drop(stdin);

    let output = match timeout(COMPILER_TIMEOUT, child.wait_with_output()).await {
        Err(_) => return Err(format!("{stage} compiler exceeded the time limit")),
        Ok(Err(error)) => return Err(format!("{stage} compiler failed: {error}")),
        Ok(Ok(output)) => output,
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        let error = format!(
            "{stage} compiler exited with code {:?}: {}{}",
            output.status.code(),
            bounded(&stdout, 2_000),
            bounded(&stderr, 2_000)
        );
        session.record(
            format!("{stage}/compiler"),
            "failed",
            None,
            Some(started.elapsed()),
            Some(command_label),
            Some(format!("stdout:\n{stdout}\nstderr:\n{stderr}")),
            Some(error.clone()),
        );
        return Err(error);
    }

    serde_json::from_str(&stdout).map_err(|error| {
        format!(
            "{stage} compiler returned invalid JSON ({error}): {}{}",
            bounded(&stdout, 2_000),
            bounded(&stderr, 2_000)
        )
    })
}

fn check_response(response: Value, stage: &str, session: &SessionLogger) -> Result<(), String> {
    if response["ok"].as_bool() == Some(true) {
        let detail = response["document"]["charts"]
            .as_array()
            .map(|charts| format!("validated {} chart(s)", charts.len()))
            .unwrap_or_else(|| "calculation module type-check passed".to_owned());
        session.record(
            format!("{stage}/compiler"),
            "passed",
            None,
            None,
            Some(detail),
            None,
            None,
        );
        return Ok(());
    }

    let errors = response["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|errors| !errors.is_empty())
        .unwrap_or_else(|| "compiler rejected the source".to_owned());
    session.record(
        format!("{stage}/compiler"),
        "failed",
        None,
        None,
        None,
        None,
        Some(errors.clone()),
    );
    Err(errors)
}

struct CommandOutput {
    success: bool,
    output: String,
}

async fn run_command(
    program: &str,
    args: &[&str],
    current_dir: &Path,
    limit: Duration,
) -> Result<CommandOutput, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(current_dir)
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("HOME", current_dir)
        .env("TMPDIR", current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = match timeout(limit, command.output()).await {
        Err(_) => return Err(format!("{program} exceeded the time limit")),
        Ok(Err(error)) => return Err(format!("could not start {program}: {error}")),
        Ok(Ok(output)) => output,
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let mut combined = stdout;
    combined.push_str(&stderr);
    Ok(CommandOutput {
        success: output.status.success(),
        output: combined,
    })
}

fn bounded(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut shortened = text.chars().take(limit).collect::<String>();
    shortened.push_str("\n[output truncated]");
    shortened
}
