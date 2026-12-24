use super::{
    context::catalog_context,
    protocol::{InputClassification, InterpreterDecision, parse_output, system_prompt},
};
use crate::{
    api::ConversationMessage,
    connectors::{AiClient, ChatMessage},
    session::SessionLogger,
};
use anyhow::{Context, Result};
use std::time::Instant;

const MAX_OUTPUT_ATTEMPTS: usize = 2;

pub(crate) enum InterpreterResult {
    Reject {
        reason: String,
    },
    Accept {
        resolved_brief: String,
        indicator_code: bool,
    },
}

pub(crate) async fn interpret(
    llm: &AiClient,
    prompt: &str,
    conversation_context: &[ConversationMessage],
    session: &SessionLogger,
) -> Result<InterpreterResult> {
    let started = Instant::now();
    session.record(
        "Interpreter",
        "started",
        None,
        None,
        Some(format!("prompt={} characters", prompt.chars().count())),
        None,
        None,
    );
    let result = interpret_inner(llm, prompt, conversation_context, session).await;
    match &result {
        Ok(InterpreterResult::Reject { reason }) => session.record(
            "Interpreter",
            "rejected",
            None,
            Some(started.elapsed()),
            None,
            Some(reason.clone()),
            None,
        ),
        Ok(InterpreterResult::Accept {
            resolved_brief,
            indicator_code,
        }) => session.record(
            "Interpreter",
            "accepted",
            None,
            Some(started.elapsed()),
            Some(format!("indicator_code={indicator_code}")),
            Some(resolved_brief.clone()),
            None,
        ),
        Err(error) => session.record(
            "Interpreter",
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

async fn interpret_inner(
    llm: &AiClient,
    prompt: &str,
    conversation_context: &[ConversationMessage],
    session: &SessionLogger,
) -> Result<InterpreterResult> {
    eprintln!(
        "[indicator-agent] Interpreter analyzing request ({} characters)",
        prompt.chars().count()
    );
    let history = conversation_context
        .iter()
        .map(|message| ChatMessage {
            role: message.role.as_str(),
            content: &message.content,
        })
        .collect::<Vec<_>>();
    let original_request = format!(
        "User message:\n{}\n\n{}",
        prompt.trim(),
        catalog_context(prompt, conversation_context)
    );
    let system = system_prompt();
    let mut decision = None;
    for attempt in 1..=MAX_OUTPUT_ATTEMPTS {
        let phase = if attempt == 1 {
            "Interpreter"
        } else {
            "Interpreter/retry"
        };
        let request = if attempt == 1 {
            original_request.clone()
        } else {
            format!(
                "{original_request}\n\nYour previous response failed the JSON contract or \
                 deterministic validation. Re-read the complete schema and requirements, \
                 then return one complete corrected JSON object. Do not add Markdown or \
                 explanation."
            )
        };
        let output = llm
            .complete_with_history(phase, &system, &history, &request, session)
            .await?;
        eprintln!(
            "[indicator-agent] Interpreter response received on attempt {attempt} ({} characters)",
            output.chars().count()
        );
        match parse_output(&output) {
            Ok(parsed) => {
                decision = Some(parsed);
                break;
            }
            Err(error) if attempt < MAX_OUTPUT_ATTEMPTS => {
                eprintln!(
                    "[indicator-agent] Interpreter decision validation failed on attempt {attempt}: {error:#}; retrying"
                );
            }
            Err(error) => {
                eprintln!("[indicator-agent] Interpreter decision validation failed: {error:#}");
                return Err(error)
                    .context("Interpreter returned an invalid decision after retrying");
            }
        }
    }
    let parsed = decision.expect("a valid decision returns from the generation loop");

    match parsed {
        InterpreterDecision::RejectRequest { reason } => {
            eprintln!(
                "[indicator-agent] Interpreter chose reject_request (reason={} characters)",
                reason.chars().count()
            );
            Ok(InterpreterResult::Reject { reason })
        }
        InterpreterDecision::CreateIndicator {
            brief,
            input_classification,
        } => {
            let indicator_code = input_classification == InputClassification::IndicatorSourceCode;
            eprintln!(
                "[indicator-agent] Interpreter accepted indicator request (input_classification={input_classification:?}, resolved brief={} characters)",
                brief.chars().count()
            );
            Ok(InterpreterResult::Accept {
                resolved_brief: brief,
                indicator_code,
            })
        }
    }
}
