use crate::{
    api::{self, ConversationMessage, UiProgressStage, UiProgressStatus},
    config::{MemoryConfig, OpenCodeServerConfig},
    connectors::{AiClient, OpenCodeSessionControl},
    prototype::subagents::{
        babel_agent,
        contract_builder::{self, ContractBuilderResult},
        implementation_memory::ImplementationMemory,
        interpreter::{self, InterpreterResult},
        spec_builder,
        spec_indicator::{self, SpecIndicatorResult},
    },
    session::SessionLogger,
    workflow::RunOutcome,
};
use anyhow::{Context, Result};
use std::time::Instant;

/// Coordinates the indicator workflow from request interpretation through contract
/// generation and compiler validation.
pub(crate) async fn run(
    llm: &AiClient,
    memory_config: &MemoryConfig,
    opencode_server: &OpenCodeServerConfig,
    user_prompt: &str,
    conversation_context: &[ConversationMessage],
    is_ui_request: bool,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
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

    api::report_ui_progress(
        is_ui_request,
        UiProgressStage::RequestReview,
        UiProgressStatus::Started,
        "Checking the indicator request…",
        None,
        None,
    );
    eprintln!("[indicator-agent] master dispatching to Interpreter");

    let result = async {
        let interpreter_result =
            interpreter::interpret(llm, user_prompt, conversation_context, session).await?;
        api::report_ui_progress(
            is_ui_request,
            UiProgressStage::RequestReview,
            UiProgressStatus::Completed,
            "Request review complete.",
            None,
            None,
        );
        match interpreter_result {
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
                    api::report_ui_progress(
                        is_ui_request,
                        UiProgressStage::SourceTranslation,
                        UiProgressStatus::Started,
                        "Translating the supplied indicator calculations…",
                        None,
                        None,
                    );
                    eprintln!("[indicator-agent] master dispatching to BabelAgent");
                    let translation =
                        babel_agent::translate(llm, user_prompt, &resolved_brief, session).await?;
                    api::report_ui_progress(
                        is_ui_request,
                        UiProgressStage::SourceTranslation,
                        UiProgressStatus::Completed,
                        "Calculation translation complete.",
                        None,
                        None,
                    );
                    Some(translation)
                } else {
                    None
                };

                api::report_ui_progress(
                    is_ui_request,
                    UiProgressStage::Specification,
                    UiProgressStatus::Started,
                    "Creating the technical specification…",
                    None,
                    None,
                );
                eprintln!("[indicator-agent] master dispatching to specIndicator");
                let specification_result = spec_indicator::create(
                    llm,
                    user_prompt,
                    conversation_context,
                    &resolved_brief,
                    babel_translation.as_deref(),
                    session,
                )
                .await?;
                match specification_result {
                    SpecIndicatorResult::Blocked { questions } => {
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::Specification,
                            UiProgressStatus::Completed,
                            "Specification review found details that need your input.",
                            None,
                            None,
                        );
                        Ok(RunOutcome::Blocked { questions })
                    }
                    SpecIndicatorResult::Created { specification } => {
                        let path = session
                            .write_spec(&specification)
                            .context("could not save the indicator specification")?;
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::Specification,
                            UiProgressStatus::Completed,
                            "Technical specification created and saved.",
                            None,
                            None,
                        );
                        if is_ui_request
                            && let Err(error) = api::emit_ui_event(&api::UiEvent::SpecificationCreated {
                                message: "Technical specification created.".to_owned(),
                                session_id: session.id(),
                                path: path.to_string_lossy().replace('\\', "/"),
                                specification: specification.clone(),
                            })
                        {
                            eprintln!(
                                "[indicator-agent] could not send specification to the UI: {error:#}"
                            );
                        }
                        let implementation_directory = session
                            .prepare_indicator_dir()
                            .context("could not prepare the indicator implementation directory")?;

                        if memory_config.implementation_memory_enabled {
                            api::report_ui_progress(
                                is_ui_request,
                                UiProgressStage::MemoryLookup,
                                UiProgressStatus::Started,
                                "Checking for a reusable prior implementation…",
                                None,
                                None,
                            );
                        }
                        let implementation_memory =
                            open_implementation_memory(memory_config, session).await;
                        let mut memory_status_message = None;
                        let memory_reference = if let Some(memory) = &implementation_memory {
                            match memory.retrieve(&specification, session).await {
                                Ok(Some(candidate)) => {
                                    memory_status_message =
                                        Some("Found a prior implementation reference.".to_owned());
                                    Some(candidate.prompt_reference())
                                }
                                Ok(None) => {
                                    memory_status_message =
                                        Some("No prior implementation reference was found.".to_owned());
                                    None
                                }
                                Err(error) => {
                                    eprintln!(
                                        "[indicator-agent] implementation memory retrieval failed; continuing without a reference: {error:#}"
                                    );
                                    session.record(
                                        "implementation_memory/retrieval",
                                        "unavailable",
                                        None,
                                        None,
                                        None,
                                        None,
                                        Some(format!("{error:#}")),
                                    );
                                    memory_status_message = Some(
                                        "Prior implementation lookup was unavailable; continuing without it."
                                            .to_owned(),
                                    );
                                    None
                                }
                            }
                        } else {
                            if memory_config.implementation_memory_enabled {
                                memory_status_message = Some(
                                    "Prior implementation lookup was unavailable; continuing without it."
                                        .to_owned(),
                                );
                            }
                            None
                        };

                        if let Some(message) = memory_status_message {
                            api::report_ui_progress(
                                is_ui_request,
                                UiProgressStage::MemoryLookup,
                                UiProgressStatus::Completed,
                                message,
                                None,
                                None,
                            );
                        }
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::Implementation,
                            UiProgressStatus::Started,
                            "Building the indicator calculation, visuals, and tests…",
                            None,
                            None,
                        );
                        let spec_builder_result = spec_builder::build(
                            opencode_server,
                            session,
                            session_control,
                            &path,
                            &implementation_directory,
                            memory_reference,
                        )
                        .await
                        .context("specBuilder could not implement the specification")?;
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::Implementation,
                            UiProgressStatus::Completed,
                            "Indicator implementation created.",
                            None,
                            None,
                        );
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::ContractComposition,
                            UiProgressStatus::Started,
                            "Preparing to combine calculation and visual behavior…",
                            Some(1),
                            Some(2),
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
                            session_control,
                            &path,
                            &implementation_directory,
                            is_ui_request,
                        )
                        .await
                        .context("contractBuilder could not create a compiler-valid contract")?;
                        api::report_ui_progress(
                            is_ui_request,
                            UiProgressStage::ContractComposition,
                            UiProgressStatus::Completed,
                            "Compiler contract created.",
                            None,
                            None,
                        );

                        if let Some(memory) = implementation_memory {
                            api::report_ui_progress(
                                is_ui_request,
                                UiProgressStage::MemoryStorage,
                                UiProgressStatus::Started,
                                "Saving the validated implementation for future reference…",
                                None,
                                None,
                            );
                            if let Err(error) = memory
                                .store_compiler_validated(
                                    &specification,
                                    &implementation_directory,
                                    session,
                                )
                                .await
                            {
                                eprintln!(
                                    "[indicator-agent] implementation memory storage failed; generated output remains available: {error:#}"
                                );
                                session.record(
                                    "implementation_memory/store",
                                    "unavailable",
                                    None,
                                    None,
                                    Some("validation=contract_compiled_tests_not_run".to_owned()),
                                    None,
                                    Some(format!("{error:#}")),
                                );
                                api::report_ui_progress(
                                    is_ui_request,
                                    UiProgressStage::MemoryStorage,
                                    UiProgressStatus::Completed,
                                    "Implementation was generated; the reusable reference could not be saved.",
                                    None,
                                    None,
                                );
                            } else {
                                api::report_ui_progress(
                                    is_ui_request,
                                    UiProgressStage::MemoryStorage,
                                    UiProgressStatus::Completed,
                                    "Validated implementation saved for future reference.",
                                    None,
                                    None,
                                );
                            }
                        }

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
        Ok(RunOutcome::Cancelled) => session.record(
            "master",
            "cancelled",
            None,
            Some(started.elapsed()),
            Some("The user requested that the workflow stop.".to_owned()),
            None,
            None,
        ),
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
        Ok(RunOutcome::QuickEditCreated {
            contract_path,
            opencode_session_id,
            generated_files,
        }) => session.record(
            "master",
            "completed",
            None,
            Some(started.elapsed()),
            Some(format!(
                "unexpected_quick_edit_outcome=true, contract_path={}, opencode_session_id={}, generated_files={}",
                contract_path.display(),
                opencode_session_id,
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

async fn open_implementation_memory(
    config: &MemoryConfig,
    session: &SessionLogger,
) -> Option<ImplementationMemory> {
    if !config.implementation_memory_enabled {
        session.record(
            "implementation_memory/open",
            "skipped",
            None,
            None,
            Some("reason=disabled".to_owned()),
            None,
            None,
        );
        return None;
    }

    match ImplementationMemory::open(config).await {
        Ok(memory) => {
            session.record(
                "implementation_memory/open",
                "completed",
                None,
                None,
                Some(format!(
                    "database={}",
                    config.implementation_memory_database_path.display()
                )),
                None,
                None,
            );
            Some(memory)
        }
        Err(error) => {
            eprintln!(
                "[indicator-agent] implementation memory unavailable; continuing without memory: {error:#}"
            );
            session.record(
                "implementation_memory/open",
                "unavailable",
                None,
                None,
                None,
                None,
                Some(format!("{error:#}")),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_implementation_memory_does_not_open_or_create_its_database() {
        let root = tempfile::tempdir().unwrap();
        let config = MemoryConfig {
            embedding_endpoint: "http://127.0.0.1:1".to_owned(),
            embedding_model_id: "test-model".to_owned(),
            embedding_model_revision: "test-revision".to_owned(),
            embedding_dimensions: 3,
            embedding_timeout_seconds: 1,
            database_path: root.path().join("knowledge.lancedb"),
            implementation_memory_database_path: root.path().join("implementation_memory.lancedb"),
            implementation_memory_enabled: false,
        };
        let session = SessionLogger::new();

        assert!(
            open_implementation_memory(&config, &session)
                .await
                .is_none()
        );
        assert!(!config.implementation_memory_database_path.exists());
    }
}
