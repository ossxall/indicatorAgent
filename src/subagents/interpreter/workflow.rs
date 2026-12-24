use super::{
    context::catalog_context,
    protocol::{InputKind, InterpreterOutput, SYSTEM_PROMPT, parse_output},
};
use crate::{
    api::ConversationMessage,
    connectors::{AiClient, ChatMessage},
    session::SessionLogger,
};
use anyhow::{Context, Result};
use std::time::Instant;

const MAX_OUTPUT_ATTEMPTS: usize = 2;

pub(crate) enum Interpretation {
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
) -> Result<Interpretation> {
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
        Ok(Interpretation::Reject { reason }) => session.record(
            "Interpreter",
            "rejected",
            None,
            Some(started.elapsed()),
            None,
            Some(reason.clone()),
            None,
        ),
        Ok(Interpretation::Accept {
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
) -> Result<Interpretation> {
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
    let mut previous_error = None;
    let parsed = 'attempts: {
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
                    "{original_request}\n\nYour previous response did not match the required \
                     JSON contract: {}. Return a complete corrected JSON object using exactly \
                     one of the documented actions. Do not add Markdown or explanation.",
                    previous_error.as_deref().unwrap_or("invalid output")
                )
            };
            let output = llm
                .complete_with_history(phase, SYSTEM_PROMPT, &history, &request, session)
                .await?;
            eprintln!(
                "[indicator-agent] Interpreter response received on attempt {attempt} ({} characters)",
                output.chars().count()
            );
            match parse_output(&output) {
                Ok(parsed) => break 'attempts parsed,
                Err(error) if attempt < MAX_OUTPUT_ATTEMPTS => {
                    eprintln!(
                        "[indicator-agent] Interpreter response parsing failed on attempt {attempt}: {error:#}; retrying"
                    );
                    previous_error = Some(format!("{error:#}"));
                }
                Err(error) => {
                    eprintln!("[indicator-agent] Interpreter response parsing failed: {error:#}");
                    return Err(error).context("Interpreter returned invalid JSON after retrying");
                }
            }
        }
        unreachable!("generation loop always returns or propagates an error")
    };

    match parsed {
        InterpreterOutput::RejectRequest { reason } => {
            eprintln!(
                "[indicator-agent] Interpreter chose reject_request (reason={} characters)",
                reason.chars().count()
            );
            let reason = if reason.trim().is_empty() {
                eprintln!(
                    "[indicator-agent] Interpreter returned an empty rejection reason; using fallback"
                );
                "Describe the indicator you want and at least one concrete calculation rule (for example, the input price and a period).".to_owned()
            } else {
                reason.trim().to_owned()
            };
            Ok(Interpretation::Reject { reason })
        }
        InterpreterOutput::CreateIndicator {
            resolved_brief,
            input_kind,
        } => {
            if resolved_brief.trim().is_empty() {
                eprintln!(
                    "[indicator-agent] Interpreter chose create_indicator but returned an empty resolved brief"
                );
                return Ok(Interpretation::Reject {
                    reason: "The request does not include a concrete indicator specification."
                        .to_owned(),
                });
            }
            eprintln!(
                "[indicator-agent] Interpreter accepted indicator request (input_kind={input_kind:?}, resolved brief={} characters)",
                resolved_brief.chars().count()
            );
            Ok(Interpretation::Accept {
                resolved_brief: resolved_brief.trim().to_owned(),
                indicator_code: input_kind == InputKind::IndicatorCode,
            })
        }
    }
}
