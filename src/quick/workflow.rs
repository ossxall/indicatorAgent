use crate::{
    api::{self, ConversationMessage, RequestMode, UiProgressStage, UiProgressStatus},
    config::OpenCodeServerConfig,
    connectors::OpenCodeSessionControl,
    quick::builder,
    session::SessionLogger,
    workflow::RunOutcome,
};
use anyhow::{Context, Result};
use std::{path::PathBuf, time::Instant};

pub(crate) async fn run(
    opencode_server: &OpenCodeServerConfig,
    edit_instruction: &str,
    contract_source: &str,
    conversation_context: &[ConversationMessage],
    is_ui_request: bool,
    session: &SessionLogger,
    session_control: &OpenCodeSessionControl,
) -> Result<RunOutcome> {
    let started = Instant::now();
    session.record(
        "quickEdit",
        "started",
        None,
        None,
        Some(format!(
            "mode={}, instruction_characters={}, source_characters={}, context_messages={}",
            RequestMode::QuickEdit.as_str(),
            edit_instruction.chars().count(),
            contract_source.chars().count(),
            conversation_context.len()
        )),
        None,
        None,
    );
    api::report_ui_progress(
        is_ui_request,
        UiProgressStage::QuickEdit,
        UiProgressStatus::Started,
        "Preparing a private Quick Edit session…",
        None,
        None,
    );

    let result = async {
        let (indicator_directory, input_contract_path, contract_path) = session
            .prepare_quick_edit_session(contract_source)
            .context("could not create the private Quick Edit session")?;
        builder::build(
            opencode_server,
            session,
            session_control,
            &indicator_directory,
            &input_contract_path,
            &contract_path,
            edit_instruction,
            conversation_context,
            is_ui_request,
        )
        .await
        .context("Quick Edit could not produce a compiler-valid contract")
    }
    .await;

    match &result {
        Ok(result) => session.record(
            "quickEdit",
            "completed",
            None,
            Some(started.elapsed()),
            Some(format!(
                "mode={}, contract_path={}, opencode_session_id={}, generated_files={}",
                RequestMode::QuickEdit.as_str(),
                result.contract_path.display(),
                result.opencode_session_id,
                result.generated_files.len()
            )),
            None,
            None,
        ),
        Err(error) => {
            api::report_ui_progress(
                is_ui_request,
                UiProgressStage::QuickEdit,
                UiProgressStatus::Failed,
                "Quick Edit failed before a validated result was produced.",
                None,
                None,
            );
            session.record(
                "quickEdit",
                "failed",
                None,
                Some(started.elapsed()),
                None,
                None,
                Some(format!("{error:#}")),
            );
        }
    }

    result.map(|result| RunOutcome::QuickEditCreated {
        contract_path: PathBuf::from(result.contract_path),
        opencode_session_id: result.opencode_session_id,
        generated_files: result.generated_files,
    })
}
