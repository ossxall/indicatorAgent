use crate::{
    llm::LlmClient,
    subagents::{
        interpreter::{self, Interpretation},
        spec_builder::{self, BuildResult},
        spec_indicator,
    },
};
use anyhow::Result;
use std::path::Path;

pub(crate) enum RunOutcome {
    Rejected {
        reason: String,
    },
    Created {
        source_path: std::path::PathBuf,
        test_path: std::path::PathBuf,
        attempts: usize,
    },
}

/// Coordinates the agents and commits generated artifacts only after validation.
pub(crate) async fn run(
    llm: &LlmClient,
    user_prompt: &str,
    output_dir: &Path,
    debug_save_spec: bool,
) -> Result<RunOutcome> {
    eprintln!("[indicator-agent] master started request");
    eprintln!("[indicator-agent] master dispatching to Interpreter");
    match interpreter::interpret(llm, user_prompt).await? {
        Interpretation::Reject { reason } => {
            eprintln!("[indicator-agent] Interpreter rejected request");
            Ok(RunOutcome::Rejected { reason })
        }
        Interpretation::Accept { specification } => {
            eprintln!("[indicator-agent] Interpreter accepted; dispatching to specIndicator");
            let spec = spec_indicator::expand(llm, user_prompt, &specification).await?;
            eprintln!(
                "[indicator-agent] specIndicator produced {} with {} test properties",
                spec.name,
                spec.properties_to_test.len()
            );
            if let Some(path) =
                spec_builder::save_expanded_spec_if_enabled(output_dir, &spec, debug_save_spec)?
            {
                eprintln!(
                    "specIndicator debug specification saved: {}",
                    path.display()
                );
            }
            eprintln!("[indicator-agent] master dispatching to specBuilder");
            match spec_builder::build_and_test(llm, &spec).await? {
                BuildResult::Passed {
                    source,
                    tests,
                    package_json,
                    attempts,
                } => {
                    let paths = spec_builder::save_artifacts(
                        output_dir,
                        &spec.name,
                        &source,
                        &tests,
                        &package_json,
                    )?;
                    eprintln!(
                        "[indicator-agent] indicator saved and validated: {}",
                        paths.source.display()
                    );
                    Ok(RunOutcome::Created {
                        source_path: paths.source,
                        test_path: paths.tests,
                        attempts,
                    })
                }
                BuildResult::Failed { attempts, details } => {
                    anyhow::bail!(
                        "No se pudo validar el indicador tras {attempts} intentos. Último error:\n{details}"
                    )
                }
            }
        }
    }
}
