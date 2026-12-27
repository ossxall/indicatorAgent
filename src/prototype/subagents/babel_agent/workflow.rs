use super::prompt::{system_prompt, translation_prompt};
use crate::{connectors::AiClient, session::SessionLogger};
use anyhow::Result;
use std::time::Instant;

pub(crate) async fn translate(
    llm: &AiClient,
    source_code: &str,
    resolved_brief: &str,
    session: &SessionLogger,
) -> Result<String> {
    let started = Instant::now();
    session.record(
        "BabelAgent",
        "started",
        None,
        None,
        Some(format!(
            "source_code={} characters",
            source_code.chars().count()
        )),
        None,
        None,
    );

    let translation_prompt = translation_prompt(source_code, resolved_brief);

    eprintln!(
        "[indicator-agent] BabelAgent starting Python translation ({} characters)",
        translation_prompt.chars().count()
    );
    let result = llm
        .complete(
            "BabelAgent/translation",
            system_prompt(),
            &translation_prompt,
            session,
        )
        .await;

    match &result {
        Ok(translation) => {
            eprintln!(
                "[indicator-agent] BabelAgent translation received ({} characters)",
                translation.chars().count()
            );
            session.record(
                "BabelAgent",
                "completed",
                None,
                Some(started.elapsed()),
                Some("completed one Python translation request".to_owned()),
                Some(translation.clone()),
                None,
            );
        }
        Err(error) => session.record(
            "BabelAgent",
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
