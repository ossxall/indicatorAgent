use crate::{
    api::{self, ConversationMessage},
    config::OpenCodeServerConfig,
    connectors::AiClient,
    session::SessionLogger,
    subagents::{
        babel_agent,
        contract_builder::{self, ContractBuilderResult},
        interpreter::{self, InterpreterResult},
        spec_builder,
        spec_indicator::{self, SpecIndicatorResult},
    },
};
use anyhow::{Context, Result};
use std::{path::PathBuf, time::Instant};

pub(crate) enum RunOutcome {
    Rejected {
        reason: String,
    },
    Blocked {
        questions: String,
    },
    ContractCreated {
        path: PathBuf,
        implementation_directory: PathBuf,
        contract_path: PathBuf,
        spec_builder_opencode_session_id: String,
        contract_builder_opencode_session_id: String,
        generated_files: Vec<String>,
    },
}

/// Coordinates the indicator workflow from request interpretation through contract
/// generation and compiler validation.
pub(crate) async fn run(
    llm: &AiClient,
    opencode_server: &OpenCodeServerConfig,
    user_prompt: &str,
    conversation_context: &[ConversationMessage],
    is_ui_request: bool,
    session: &SessionLogger,
) -> Result<RunOutcome> {
    let started = Instant::now();
    session.record(
        "master",
        "started",
        None,
        None,
        Some(format!("prompt={} characters", user_prompt.chars().count())),
        None,
        None,
    );

    api::report_ui_progress(is_ui_request, "Checking the request…");
    eprintln!("[indicator-agent] master dispatching to Interpreter");

    let result = async {
        match interpreter::interpret(llm, user_prompt, conversation_context, session).await? {
            InterpreterResult::Reject { reason } => {
                eprintln!(
                    "[indicator-agent] Interpreter rejected request (reason={} characters, elapsed={:.1}s)",
                    reason.chars().count(),
                    started.elapsed().as_secs_f64()
                );
                Ok(RunOutcome::Rejected { reason })
            }
            InterpreterResult::Accept {
                resolved_brief,
                indicator_code,
            } => {
                let babel_translation = if indicator_code {
                    api::report_ui_progress(is_ui_request, "Translating indicator calculations…");
                    eprintln!("[indicator-agent] master dispatching to BabelAgent");
                    Some(
                        babel_agent::translate(llm, user_prompt, &resolved_brief, session).await?,
                    )
                } else {
                    None
                };

                api::report_ui_progress(is_ui_request, "Creating the technical specification…");
                eprintln!("[indicator-agent] master dispatching to specIndicator");
                match spec_indicator::create(
                    llm,
                    user_prompt,
                    conversation_context,
                    &resolved_brief,
                    babel_translation.as_deref(),
                    session,
                )
                .await?
                {
                    SpecIndicatorResult::Blocked { questions } => {
                        Ok(RunOutcome::Blocked { questions })
                    }
                    SpecIndicatorResult::Created { specification } => {
                        let path = session
                            .write_spec(&specification)
                            .context("could not save the indicator specification")?;
                        let implementation_directory = session
                            .prepare_indicator_dir()
                            .context("could not prepare the indicator implementation directory")?;
                        api::report_ui_progress(
                            is_ui_request,
                            "Specification saved. Starting implementation…",
                        );
                        let spec_builder_result = spec_builder::build(
                            opencode_server,
                            session,
                            &path,
                            &implementation_directory,
                            is_ui_request,
                        )
                        .await
                        .context("specBuilder could not implement the specification")?;
                        api::report_ui_progress(
                            is_ui_request,
                            "Implementation created. Building the compiler contract…",
                        );
                        eprintln!("[indicator-agent] master dispatching to contractBuilder");
                        let ContractBuilderResult {
                            contract_path,
                            opencode_session_id: contract_builder_opencode_session_id,
                            generated_files,
                            ..
                        } = contract_builder::build(
                            opencode_server,
                            session,
                            &path,
                            &implementation_directory,
                            is_ui_request,
                        )
                        .await
                        .context("contractBuilder could not create a compiler-valid contract")?;
                        Ok(RunOutcome::ContractCreated {
                            path,
                            implementation_directory,
                            contract_path,
                            spec_builder_opencode_session_id: spec_builder_result
                                .opencode_session_id,
                            contract_builder_opencode_session_id,
                            generated_files,
                        })
                    }
                }
            }
        }
    }
    .await;

    match &result {
        Ok(RunOutcome::Rejected { reason }) => session.record(
            "master",
            "rejected",
            None,
            Some(started.elapsed()),
            None,
            Some(reason.clone()),
            None,
        ),
        Ok(RunOutcome::Blocked { questions }) => session.record(
            "master",
            "blocked",
            None,
            Some(started.elapsed()),
            None,
            Some(questions.clone()),
            None,
        ),
        Ok(RunOutcome::ContractCreated {
            path,
            implementation_directory,
            contract_path,
            spec_builder_opencode_session_id,
            contract_builder_opencode_session_id,
            generated_files,
        }) => session.record(
            "master",
            "completed",
            None,
            Some(started.elapsed()),
            Some(format!(
                "specification_path={}, implementation_directory={}, contract_path={}, specBuilder_opencode_session_id={}, contractBuilder_opencode_session_id={}, generated_files={}",
                path.display(),
                implementation_directory.display(),
                contract_path.display(),
                spec_builder_opencode_session_id,
                contract_builder_opencode_session_id,
                generated_files.len()
            )),
            None,
            None,
        ),
        Err(error) => session.record(
            "master",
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
