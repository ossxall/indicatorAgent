use crate::{
    connectors::AiClient,
    session::SessionLogger,
    subagents::{
        interpreter::{self, Interpretation},
        memory_admin::MemoryAdmin,
        spec_builder::{self, BuildResult},
        spec_indicator, visual_builder,
    },
};
use anyhow::Result;
use std::{path::Path, time::Instant};

pub(crate) enum RunOutcome {
    Rejected {
        reason: String,
    },
    Created {
        source_path: std::path::PathBuf,
        javascript_path: std::path::PathBuf,
        test_path: std::path::PathBuf,
        index_path: std::path::PathBuf,
        attempts: usize,
    },
}

/// Coordinates the agents and commits generated artifacts only after validation.
pub(crate) async fn run(
    llm: &AiClient,
    user_prompt: &str,
    output_dir: &Path,
    debug_save_spec: bool,
    memory_admin: Option<&MemoryAdmin>,
    session: &SessionLogger,
) -> Result<RunOutcome> {
    let started = Instant::now();
    session.record(
        "master",
        "started",
        None,
        None,
        Some(format!("prompt={} caracteres", user_prompt.chars().count())),
        None,
        None,
    );
    let result = run_inner(
        llm,
        user_prompt,
        output_dir,
        debug_save_spec,
        memory_admin,
        session,
    )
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
        Ok(RunOutcome::Created {
            source_path,
            javascript_path,
            test_path,
            index_path,
            attempts,
        }) => session.record(
            "master",
            "completed",
            None,
            Some(started.elapsed()),
            Some(format!("attempts={attempts}")),
            Some(format!(
                "source={}\njavascript={}\ntests={}\npreview={}",
                source_path.display(),
                javascript_path.display(),
                test_path.display(),
                index_path.display()
            )),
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

async fn run_inner(
    llm: &AiClient,
    user_prompt: &str,
    output_dir: &Path,
    debug_save_spec: bool,
    memory_admin: Option<&MemoryAdmin>,
    session: &SessionLogger,
) -> Result<RunOutcome> {
    let started = Instant::now();
    eprintln!("[indicator-agent] master started request");
    eprintln!(
        "[indicator-agent] master input size: {} characters",
        user_prompt.chars().count()
    );
    eprintln!("[indicator-agent] master dispatching to Interpreter");
    match interpreter::interpret(llm, user_prompt, session).await? {
        Interpretation::Reject { reason } => {
            eprintln!(
                "[indicator-agent] Interpreter rejected request (reason={} characters, elapsed={:.1}s)",
                reason.chars().count(),
                started.elapsed().as_secs_f64()
            );
            Ok(RunOutcome::Rejected { reason })
        }
        Interpretation::Accept { specification } => {
            eprintln!(
                "[indicator-agent] Interpreter accepted (specification={} characters); dispatching to specIndicator",
                specification.chars().count()
            );
            let mut spec =
                spec_indicator::expand(llm, user_prompt, &specification, session).await?;
            eprintln!(
                "[indicator-agent] specIndicator produced {} ({} inputs, {} parameters, {} algorithm steps, {} edge cases, {} test properties)",
                spec.name,
                spec.inputs.len(),
                spec.parameters.len(),
                spec.algorithm.len(),
                spec.edge_cases.len(),
                spec.properties_to_test.len(),
            );
            let mut reusable_implementation = None;
            let mut implementation_context = None;
            if let Some(memory_admin) = memory_admin {
                match memory_admin.retrieve_implementation(&spec, session).await {
                    Ok(Some(implementation)) if implementation.exact_contract_match => {
                        eprintln!(
                            "[indicator-agent] implementation_memory found a compatible successful implementation for {}",
                            spec.name
                        );
                        spec = implementation.spec.clone();
                        reusable_implementation = Some(implementation);
                    }
                    Ok(Some(implementation)) => {
                        let source_excerpt = implementation
                            .source
                            .chars()
                            .take(12_000)
                            .collect::<String>();
                        implementation_context = Some(format!(
                            "Especificación previa:\n{}\n\nImplementación previa (solo referencia):\n{}",
                            serde_json::to_string(&implementation.spec)?,
                            source_excerpt
                        ));
                        eprintln!(
                            "[indicator-agent] implementation_memory found a similar implementation for {}; using it only as a reference",
                            spec.name
                        );
                    }
                    Ok(None) => {}
                    Err(error) => eprintln!(
                        "[indicator-agent] implementation_memory retrieval failed; continuing without past implementations: {error:#}"
                    ),
                }
            }
            if let Some(path) =
                spec_builder::save_expanded_spec_if_enabled(output_dir, &spec, debug_save_spec)?
            {
                eprintln!(
                    "specIndicator debug specification saved: {}",
                    path.display()
                );
            }
            let knowledge_context = if let Some(memory_admin) = memory_admin {
                let retrieval_started = Instant::now();
                match memory_admin.retrieve_for_spec(&spec, session).await {
                    Ok(fragments) => {
                        eprintln!(
                            "[indicator-agent] memory_admin retrieved {} curated fragment(s) for {} in {:.1}s",
                            fragments.len(),
                            spec.name,
                            retrieval_started.elapsed().as_secs_f64()
                        );
                        if fragments.is_empty() {
                            None
                        } else {
                            Some(serde_json::to_string(&fragments)?)
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "[indicator-agent] memory_admin retrieval failed; building without examples: {error:#}"
                        );
                        None
                    }
                }
            } else {
                None
            };
            eprintln!("[indicator-agent] master dispatching to specBuilder");
            let reusable_artifacts = reusable_implementation.as_ref().map(|implementation| {
                (
                    implementation.source.as_str(),
                    implementation.tests.as_str(),
                )
            });
            match spec_builder::build_and_test(
                llm,
                &spec,
                knowledge_context.as_deref(),
                implementation_context.as_deref(),
                reusable_artifacts,
                session,
            )
            .await?
            {
                BuildResult::Passed {
                    spec: validated_spec,
                    source,
                    javascript,
                    tests,
                    package_json,
                    attempts,
                } => {
                    eprintln!(
                        "[indicator-agent] specBuilder passed after {attempts} attempt(s); dispatching to visualBuilder"
                    );
                    let index_html = visual_builder::build_index_html(
                        llm,
                        &validated_spec,
                        user_prompt,
                        session,
                    )
                    .await;
                    eprintln!(
                        "[indicator-agent] visualBuilder created index.html ({} characters); saving artifacts",
                        index_html.chars().count()
                    );
                    let paths = spec_builder::save_artifacts(
                        output_dir,
                        &validated_spec.name,
                        &source,
                        &javascript,
                        &tests,
                        &package_json,
                        &index_html,
                    )?;
                    if let Some(memory_admin) = memory_admin
                        && let Err(error) = memory_admin
                            .store_successful_implementation(
                                &validated_spec,
                                &source,
                                &tests,
                                session,
                            )
                            .await
                    {
                        eprintln!(
                            "[indicator-agent] successful indicator was not added to implementation_memory: {error:#}"
                        );
                        session.record(
                            "memory_admin/implementation_memory/store",
                            "failed",
                            None,
                            None,
                            Some(format!("indicator={}", validated_spec.name)),
                            None,
                            Some(format!("{error:#}")),
                        );
                    }
                    eprintln!(
                        "[indicator-agent] indicator artifacts saved and validated (code={}, tests={}, preview={}, total_elapsed={:.1}s)",
                        paths.source.display(),
                        paths.tests.display(),
                        paths.index.display(),
                        started.elapsed().as_secs_f64()
                    );
                    Ok(RunOutcome::Created {
                        source_path: paths.source,
                        javascript_path: paths.javascript,
                        test_path: paths.tests,
                        index_path: paths.index,
                        attempts,
                    })
                }
                BuildResult::Failed { attempts, details } => {
                    eprintln!(
                        "[indicator-agent] specBuilder exhausted {attempts} attempts (last diagnostic={} characters, total_elapsed={:.1}s)",
                        details.chars().count(),
                        started.elapsed().as_secs_f64()
                    );
                    anyhow::bail!(
                        "No se pudo validar el indicador tras {attempts} intentos. Último error:\n{details}"
                    )
                }
            }
        }
    }
}
