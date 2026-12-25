use crate::{
    api::{self, ConversationMessage},
    connectors::AiClient,
    session::SessionLogger,
    subagents::interpreter::{self, InterpreterResult},
};
use anyhow::Result;
use std::time::Instant;

pub(crate) enum RunOutcome {
    Rejected { reason: String },
}

/// Checks whether a request is in scope.
///
/// Indicator generation is unavailable while the specIndicator and specBuilder
/// agents are absent from this repository.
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
            InterpreterResult::Accept { .. } => {
                anyhow::bail!(
                    "Indicator generation is unavailable because the specIndicator and specBuilder agents have been removed."
                )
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
