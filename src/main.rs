mod api;
mod config;
mod connectors;
mod contract_validation;
mod prototype;
mod quick;
mod session;
mod tools;
mod workflow;

use anyhow::{Context, Result};
use session::SessionLogger;
use std::{env, io::Read, time::Instant};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::watch,
};

#[tokio::main]
async fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.len() == 1 && args[0] == "serve" {
        return api::serve().await;
    }

    let (
        prompt_override,
        conversation_context,
        is_ui_request,
        stop_receiver,
        request_mode,
        contract_source,
    ) = match args.first().map(String::as_str) {
        Some("__run_chat") => {
            let mut stdin = BufReader::new(tokio::io::stdin());
            let mut serialized_request = String::new();
            stdin
                .read_line(&mut serialized_request)
                .await
                .context("could not read conversation for internal run")?;
            let command: api::InternalAgentCommand =
                serde_json::from_str(serialized_request.trim())
                    .context("could not parse conversation for internal run")?;
            let request = match command {
                api::InternalAgentCommand::Run { request } => request,
                api::InternalAgentCommand::Stop => {
                    anyhow::bail!("stop command arrived before the chat request")
                }
            };
            let current_message = request
                .messages
                .last()
                .context("conversation is empty for internal run")?;
            if current_message.role != api::MessageRole::User {
                anyhow::bail!("latest conversation message must be from the user");
            }
            let (stop_sender, stop_receiver) = watch::channel(false);
            tokio::spawn(async move {
                let mut line = String::new();
                loop {
                    line.clear();
                    match stdin.read_line(&mut line).await {
                        Ok(0) => break,
                        Ok(_) => {
                            match serde_json::from_str::<api::InternalAgentCommand>(line.trim()) {
                                Ok(api::InternalAgentCommand::Stop) => {
                                    let _ = stop_sender.send(true);
                                    break;
                                }
                                Ok(api::InternalAgentCommand::Run { .. }) => eprintln!(
                                    "[indicator-agent] ignored a second run command on the chat control stream"
                                ),
                                Err(error) => eprintln!(
                                    "[indicator-agent] ignored an invalid chat control command: {error}"
                                ),
                            }
                        }
                        Err(error) => {
                            eprintln!(
                                "[indicator-agent] could not read the chat control stream: {error}"
                            );
                            break;
                        }
                    }
                }
            });
            (
                Some(current_message.content.clone()),
                request.messages[..request.messages.len() - 1].to_vec(),
                true,
                Some(stop_receiver),
                request.mode,
                request.contract_source,
            )
        }
        Some("__run_prompt") => (
            Some(
                args.get(1)
                    .cloned()
                    .context("missing prompt for internal run")?,
            ),
            Vec::new(),
            true,
            None,
            api::RequestMode::Prototype,
            None,
        ),
        _ => (
            None,
            Vec::new(),
            false,
            None,
            api::RequestMode::Prototype,
            None,
        ),
    };
    let session = SessionLogger::new();
    let session_control = connectors::OpenCodeSessionControl::default();
    eprintln!("[indicator-agent] starting session {}", session.id());
    session.record(
        "workflow",
        "mode_selected",
        None,
        None,
        Some(format!("mode={}", request_mode.as_str())),
        None,
        None,
    );
    let result = match stop_receiver {
        Some(mut stop_receiver) => tokio::select! {
            biased;
            _ = wait_for_stop(&mut stop_receiver) => {
                match session_control.interrupt_active().await {
                    Ok(Some(interrupt)) => {
                        let detail = format!(
                            "session_id={}, interrupted={}",
                            interrupt.session_id, interrupt.interrupted
                        );
                        eprintln!("[indicator-agent] OpenCode interrupt completed ({detail})");
                        session.record(
                            "opencode/interrupt",
                            "completed",
                            None,
                            None,
                            Some(detail),
                            None,
                            None,
                        );
                    }
                    Ok(None) => {
                        eprintln!("[indicator-agent] no active OpenCode session needed interruption");
                    }
                    Err(error) => {
                        eprintln!(
                            "[indicator-agent] OpenCode interrupt failed; continuing cancellation: {error:#}"
                        );
                        session.record(
                            "opencode/interrupt",
                            "failed",
                            None,
                            None,
                            None,
                            None,
                            Some(format!("{error:#}")),
                        );
                    }
                }
                session.record(
                    "master",
                    "cancelled",
                    None,
                    None,
                    Some("The user requested that the workflow stop.".to_owned()),
                    None,
                    None,
                );
                session.record("request", "cancelled", None, None, None, None, None);
                Ok(workflow::RunOutcome::Cancelled)
            }
            result = run(
                &session,
                request_mode,
                prompt_override,
                contract_source,
                &conversation_context,
                is_ui_request,
                &session_control,
            ) => result,
        },
        None => {
            run(
                &session,
                request_mode,
                prompt_override,
                contract_source,
                &conversation_context,
                is_ui_request,
                &session_control,
            )
            .await
        }
    };
    let status = match &result {
        Ok(workflow::RunOutcome::Cancelled) => "cancelled",
        Ok(workflow::RunOutcome::Rejected { .. }) => "rejected",
        Ok(workflow::RunOutcome::Blocked { .. }) => "blocked",
        Ok(workflow::RunOutcome::ContractCreated { .. }) => "succeeded",
        Ok(workflow::RunOutcome::QuickEditCreated { .. }) => "succeeded",
        Err(error) => {
            session.record(
                "request",
                "failed",
                None,
                None,
                None,
                None,
                Some(format!("{error:#}")),
            );
            "failed"
        }
    };
    session.finish(status);

    match session.persist() {
        Ok(path) => {
            eprintln!(
                "[indicator-agent] session {} logs saved to {}",
                session.id(),
                path.display()
            );
        }
        Err(error) => {
            eprintln!(
                "[indicator-agent] could not persist session {} logs: {error:#}",
                session.id()
            );
            return match result {
                Err(run_error) => {
                    Err(run_error
                        .context(format!("session logs could not be saved either: {error}")))
                }
                Ok(_) => Err(error).context("could not save session logs"),
            };
        }
    }

    if is_ui_request {
        let event = match &result {
            Ok(workflow::RunOutcome::Cancelled) => api::UiEvent::Cancelled {
                message: "The agent stopped at your request.".to_owned(),
                session_id: session.id(),
            },
            Ok(workflow::RunOutcome::Rejected { reason }) => api::UiEvent::Rejected {
                message: reason.clone(),
                session_id: session.id().to_owned(),
            },
            Ok(workflow::RunOutcome::Blocked { questions }) => api::UiEvent::Blocked {
                message: questions.clone(),
                session_id: session.id().to_owned(),
            },
            Ok(workflow::RunOutcome::ContractCreated { contract_path, .. }) => {
                let source = match std::fs::read_to_string(contract_path) {
                    Ok(source) => Some(source),
                    Err(error) => {
                        eprintln!(
                            "[indicator-agent] generated contract could not be attached to the UI response: {error}"
                        );
                        None
                    }
                };
                let message = if source.is_some() {
                    "Indicator contract generated and compiler-validated. Generated tests were not run."
                } else {
                    "Indicator contract generated and compiler-validated, but could not be attached to this chat. Open the session timeline."
                };
                api::UiEvent::Completed {
                    message: message.to_owned(),
                    session_id: session.id().to_owned(),
                    operation: api::RequestMode::Prototype,
                    source,
                    contract_path: contract_path.to_string_lossy().replace('\\', "/"),
                }
            }
            Ok(workflow::RunOutcome::QuickEditCreated { contract_path, .. }) => {
                let source = match std::fs::read_to_string(contract_path) {
                    Ok(source) => Some(source),
                    Err(error) => {
                        eprintln!(
                            "[indicator-agent] edited contract could not be attached to the UI response: {error}"
                        );
                        None
                    }
                };
                let message = if source.is_some() {
                    "Edited contract passed compiler validation."
                } else {
                    "Edited contract passed compiler validation, but could not be attached to this chat. Open the session timeline."
                };
                api::UiEvent::Completed {
                    message: message.to_owned(),
                    session_id: session.id().to_owned(),
                    operation: api::RequestMode::QuickEdit,
                    source,
                    contract_path: contract_path.to_string_lossy().replace('\\', "/"),
                }
            }
            Err(_) => api::UiEvent::Error {
                message: "Indicator generation failed. Open the session timeline for details, then try again."
                    .to_owned(),
                session_id: Some(session.id().to_owned()),
            },
        };
        if let Err(error) = api::emit_ui_event(&event) {
            eprintln!("[indicator-agent] could not write final UI event: {error:#}");
        }
    }

    result.map(|_| ())
}

async fn wait_for_stop(receiver: &mut watch::Receiver<bool>) {
    loop {
        if *receiver.borrow_and_update() {
            return;
        }
        if receiver.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_for_stop_completes_after_a_stop_command() {
        let (sender, mut receiver) = watch::channel(false);
        sender.send(true).unwrap();

        wait_for_stop(&mut receiver).await;
    }
}

async fn run(
    session: &SessionLogger,
    request_mode: api::RequestMode,
    prompt_override: Option<String>,
    contract_source: Option<String>,
    conversation_context: &[api::ConversationMessage],
    is_ui_request: bool,
    session_control: &connectors::OpenCodeSessionControl,
) -> Result<workflow::RunOutcome> {
    let started = Instant::now();
    session.record("request", "started", None, None, None, None, None);
    api::report_ui_progress(
        is_ui_request,
        api::UiProgressStage::Preparing,
        api::UiProgressStatus::Started,
        "Preparing the agent…",
        None,
        None,
    );
    session.record("configuration", "started", None, None, None, None, None);
    let config = match config::Config::from_env() {
        Ok(config) => {
            let summary = format!(
                "{}\n{}",
                config.summary(),
                connectors::chat_configuration_summary(&config.chat)
            );
            eprintln!("[indicator-agent] current agent configuration:\n{summary}");
            session.record(
                "configuration",
                "completed",
                None,
                None,
                Some(summary),
                None,
                None,
            );
            config
        }
        Err(error) => {
            session.record(
                "configuration",
                "failed",
                None,
                None,
                None,
                None,
                Some(format!("{error:#}")),
            );
            return Err(error);
        }
    };

    let prompt = match prompt_override {
        Some(prompt) => prompt,
        None => {
            let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
            if !args.trim().is_empty() {
                args
            } else {
                eprintln!("[indicator-agent] reading prompt from stdin");
                let mut input = String::new();
                std::io::stdin()
                    .read_to_string(&mut input)
                    .context("could not read the prompt from stdin")?;
                input
            }
        }
    };

    session.record(
        "input",
        "received",
        None,
        None,
        Some(format!("{} characters", prompt.chars().count())),
        Some(prompt.clone()),
        None,
    );
    if prompt.trim().is_empty() {
        eprintln!("[indicator-agent] request stopped: prompt is empty");
        anyhow::bail!("Enter a brief indicator specification.");
    }
    eprintln!(
        "[indicator-agent] prompt received ({} characters)",
        prompt.chars().count()
    );

    let llm = if request_mode == api::RequestMode::Prototype {
        session.record("llm/configuration", "started", None, None, None, None, None);
        match connectors::AiClient::from_env(&config.chat) {
            Ok(llm) => {
                session.record(
                    "llm/configuration",
                    "completed",
                    None,
                    None,
                    None,
                    None,
                    None,
                );
                Some(llm)
            }
            Err(error) => {
                session.record(
                    "llm/configuration",
                    "failed",
                    None,
                    None,
                    None,
                    None,
                    Some(format!("{error:#}")),
                );
                return Err(error);
            }
        }
    } else {
        session.record(
            "llm/configuration",
            "skipped",
            None,
            None,
            Some("reason=Quick Edit uses the configured OpenCode Server model".to_owned()),
            None,
            None,
        );
        None
    };
    api::report_ui_progress(
        is_ui_request,
        api::UiProgressStage::Preparing,
        api::UiProgressStatus::Completed,
        "Agent is ready.",
        None,
        None,
    );

    let outcome = workflow::run(
        request_mode,
        llm.as_ref(),
        &config.memory,
        &config.opencode_server,
        &prompt,
        contract_source.as_deref(),
        conversation_context,
        is_ui_request,
        session,
        session_control,
    )
    .await
    .map_err(|error| {
        eprintln!(
            "[indicator-agent] request failed after {:.1}s: {error:#}",
            started.elapsed().as_secs_f64()
        );
        error
    })?;

    match &outcome {
        workflow::RunOutcome::Cancelled => {
            eprintln!(
                "[indicator-agent] request stopped by the user after {:.1}s",
                started.elapsed().as_secs_f64()
            );
            session.record(
                "request",
                "cancelled",
                None,
                Some(started.elapsed()),
                None,
                None,
                None,
            );
        }
        workflow::RunOutcome::Rejected { reason } => {
            eprintln!(
                "[indicator-agent] request rejected after {:.1}s",
                started.elapsed().as_secs_f64()
            );
            if !is_ui_request {
                println!("Request rejected: {reason}");
                println!("Session: {}", session.id());
            }
            session.record(
                "request",
                "rejected",
                None,
                Some(started.elapsed()),
                None,
                Some(reason.clone()),
                None,
            );
        }
        workflow::RunOutcome::Blocked { questions } => {
            if !is_ui_request {
                println!("BLOCKED: {questions}");
                println!("Session: {}", session.id());
            }
            session.record(
                "request",
                "blocked",
                None,
                Some(started.elapsed()),
                None,
                Some(questions.clone()),
                None,
            );
        }
        workflow::RunOutcome::ContractCreated {
            path,
            implementation_directory,
            contract_path,
            spec_builder_opencode_session_id,
            contract_builder_opencode_session_id,
            generated_files,
        } => {
            eprintln!(
                "[indicator-agent] compiler contract generated at {} ({} files, contractBuilder OpenCode session {})",
                implementation_directory.display(),
                generated_files.len(),
                contract_builder_opencode_session_id
            );
            if !is_ui_request {
                println!("Specification: {}", path.display());
                println!("Implementation: {}", implementation_directory.display());
                println!("Compiler contract: {}", contract_path.display());
                println!("Session: {}", session.id());
            }
            session.record(
                "request",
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
            );
        }
        workflow::RunOutcome::QuickEditCreated {
            contract_path,
            opencode_session_id,
            generated_files,
        } => {
            eprintln!(
                "[indicator-agent] Quick Edit contract validated at {} ({} files, OpenCode session {})",
                contract_path.display(),
                generated_files.len(),
                opencode_session_id
            );
            session.record(
                "request",
                "completed",
                None,
                Some(started.elapsed()),
                Some(format!(
                    "mode=quick_edit, contract_path={}, opencode_session_id={}, generated_files={}",
                    contract_path.display(),
                    opencode_session_id,
                    generated_files.len()
                )),
                None,
                None,
            );
        }
    }

    Ok(outcome)
}
