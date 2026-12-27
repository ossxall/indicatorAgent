use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const COMPILER_TIMEOUT: Duration = Duration::from_secs(120);
const CHART_PACKAGE_BUILD_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const MAX_COMPILER_DIAGNOSTICS: usize = 25;
pub(crate) const MAX_DIAGNOSTIC_CHARACTERS: usize = 600;

#[derive(Deserialize)]
struct CompilerResponse {
    ok: bool,
    #[serde(default)]
    errors: Vec<String>,
    document: Option<Value>,
}

pub(crate) enum CompilerOutcome {
    Valid,
    Invalid(Vec<String>),
}

pub(crate) async fn build_open_charts_package(compiler_directory: &Path) -> Result<()> {
    let open_charts_directory = compiler_directory
        .parent()
        .context("the /compiler directory has no project parent")?
        .join("open-charts");
    if !open_charts_directory.is_dir() {
        bail!("the local open-charts package is not available");
    }

    let output = timeout(
        CHART_PACKAGE_BUILD_TIMEOUT,
        Command::new("npm")
            .arg("--prefix")
            .arg(&open_charts_directory)
            .args(["run", "build"])
            .current_dir(compiler_directory)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("building the local open-charts package timed out")?
    .context("could not build the local open-charts package")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let diagnostic = if stderr.trim().is_empty() {
            String::from_utf8_lossy(&output.stdout)
        } else {
            stderr
        };
        bail!(
            "building the local open-charts package failed with {}: {}",
            output.status,
            truncate(&diagnostic, MAX_DIAGNOSTIC_CHARACTERS)
        );
    }
    Ok(())
}

pub(crate) async fn compile_contract(
    compiler_directory: &Path,
    source: &str,
) -> Result<CompilerOutcome> {
    let mut child = Command::new("node")
        .args(["--import", "tsx", "compile-stdin.ts"])
        .current_dir(compiler_directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("could not start Node.js to validate the generated contract")?;
    let mut stdin = child
        .stdin
        .take()
        .context("could not open the /compiler input stream")?;
    stdin
        .write_all(source.as_bytes())
        .await
        .context("could not send the contract to /compiler")?;
    drop(stdin);

    let output = timeout(COMPILER_TIMEOUT, child.wait_with_output())
        .await
        .context("the /compiler validation timed out")?
        .context("could not read the /compiler result")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "/compiler exited with {}: {}",
            output.status,
            truncate(&stderr, MAX_DIAGNOSTIC_CHARACTERS)
        );
    }

    let response: CompilerResponse =
        serde_json::from_slice(&output.stdout).context("/compiler returned an invalid response")?;
    if response.ok {
        let document = response
            .document
            .as_ref()
            .context("/compiler reported success without returning a ChartDocument")?;
        if !is_chart_document(document) {
            bail!("/compiler reported success with an invalid ChartDocument");
        }
        Ok(CompilerOutcome::Valid)
    } else {
        Ok(CompilerOutcome::Invalid(response.errors))
    }
}

fn is_chart_document(value: &Value) -> bool {
    value.as_object().is_some_and(|document| {
        document.get("schemaVersion").and_then(Value::as_u64) == Some(1)
            && document.get("charts").is_some_and(Value::is_array)
            && document
                .get("charts")
                .and_then(Value::as_array)
                .is_some_and(|charts| !charts.is_empty())
    })
}

pub(crate) fn bound_diagnostics(errors: Vec<String>) -> Vec<String> {
    if errors.is_empty() {
        return vec!["The compiler rejected the contract without diagnostics.".to_owned()];
    }

    let has_omitted_errors = errors.len() > MAX_COMPILER_DIAGNOSTICS;
    let mut diagnostics = errors
        .into_iter()
        .take(MAX_COMPILER_DIAGNOSTICS)
        .map(|error| truncate(&error, MAX_DIAGNOSTIC_CHARACTERS))
        .collect::<Vec<_>>();
    if has_omitted_errors {
        diagnostics.push("Additional compiler diagnostics were omitted.".to_owned());
    }
    diagnostics
}

fn truncate(value: &str, max_characters: usize) -> String {
    let mut characters = value.chars();
    let prefix = characters.by_ref().take(max_characters).collect::<String>();
    if characters.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_diagnostics_and_limits_the_number_forwarded() {
        let errors = (0..30)
            .map(|index| format!("error {index}: {}", "x".repeat(900)))
            .collect::<Vec<_>>();
        let diagnostics = bound_diagnostics(errors);

        assert_eq!(diagnostics.len(), MAX_COMPILER_DIAGNOSTICS + 1);
        assert!(diagnostics[0].chars().count() <= MAX_DIAGNOSTIC_CHARACTERS + 1);
        assert_eq!(
            diagnostics.last().map(String::as_str),
            Some("Additional compiler diagnostics were omitted.")
        );
    }

    #[test]
    fn supplies_a_diagnostic_when_compiler_returns_no_errors() {
        assert_eq!(
            bound_diagnostics(Vec::new()),
            ["The compiler rejected the contract without diagnostics."]
        );
    }

    #[test]
    fn requires_a_chart_document_on_compiler_success() {
        assert!(is_chart_document(&serde_json::json!({
            "schemaVersion": 1,
            "charts": [{"id": "chart", "series": []}]
        })));
        assert!(!is_chart_document(&serde_json::json!({"ok": true})));
        assert!(!is_chart_document(&serde_json::json!({
            "schemaVersion": 1,
            "charts": []
        })));
    }
}
