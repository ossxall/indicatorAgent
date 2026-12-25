use crate::{
    api::{self, ConversationMessage},
    connectors::AiClient,
    session::SessionLogger,
    subagents::{
        babel_agent,
        interpreter::{self, InterpreterResult},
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
    SpecificationCreated {
        path: PathBuf,
        specification: String,
    },
}

/// Routes accepted indicator requests through calculation translation, when needed,
/// and creates a session-scoped technical specification.
pub(crate) async fn run(
    llm: &AiClient,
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
                        api::report_ui_progress(is_ui_request, "Specification saved.");
                        Ok(RunOutcome::SpecificationCreated { path, specification })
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
        Ok(RunOutcome::SpecificationCreated { path, .. }) => session.record(
            "master",
            "completed",
            None,
            Some(started.elapsed()),
            Some(format!("specification_path={}", path.display())),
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
