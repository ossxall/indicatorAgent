use crate::{
    api::{ConversationMessage, RequestMode},
    config::{MemoryConfig, OpenCodeServerConfig},
    connectors::{AiClient, OpenCodeSessionControl},
    prototype::workflow as prototype,
    quick::workflow as quick_edit,
    session::SessionLogger,
};
use anyhow::{Context, Result};
use std::path::PathBuf;

pub(crate) enum RunOutcome {
    Cancelled,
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
    QuickEditCreated {
        contract_path: PathBuf,
        opencode_session_id: String,
        generated_files: Vec<String>,
    },
}

pub(crate) async fn run(
    mode: RequestMode,
    llm: Option<&AiClient>,
    memory_config: &MemoryConfig,
    opencode_server: &OpenCodeServerConfig,
    user_prompt: &str,
    contract_source: Option<&str>,
    conversation_context: &[ConversationMessage],
    is_ui_request: bool,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
) -> Result<RunOutcome> {
    session.record(
        "workflow",
        "mode_selected",
        None,
        None,
        Some(format!("mode={}", mode.as_str())),
        None,
        None,
    );
    match mode {
        RequestMode::Prototype => {
            if contract_source.is_some() {
                anyhow::bail!("Prototype mode must not receive contract source");
            }
            prototype::run(
                llm.context("Prototype mode requires a configured chat client")?,
                memory_config,
                opencode_server,
                user_prompt,
                conversation_context,
                is_ui_request,
                session,
                session_control,
            )
            .await
        }
        RequestMode::QuickEdit => {
            let source =
                contract_source.context("Quick Edit mode requires a contract source snapshot")?;
            quick_edit::run(
                opencode_server,
                user_prompt,
                source,
                conversation_context,
                is_ui_request,
                session,
                session_control,
            )
            .await
        }
    }
}
