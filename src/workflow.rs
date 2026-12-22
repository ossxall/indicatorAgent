use crate::{
    api::ConversationMessage,
    connectors::AiClient,
    session::SessionLogger,
    subagents::{
        babel_agent,
        interpreter::{self, Interpretation},
        memory_admin::MemoryAdmin,
        spec_builder::{self, BuildResult},
        spec_indicator::{self, IndicatorSpec},
        visual_builder,
    },
};
use anyhow::{Context, Result};
use std::{path::Path, path::PathBuf, time::Instant};

pub(crate) enum RunOutcome {
    Rejected {
        reason: String,
    },
    Created {
        source_path: PathBuf,
        javascript_path: PathBuf,
        test_path: PathBuf,
        index_path: PathBuf,
        attempts: usize,
    },
}

/// Context assembled between spec expansion and implementation generation.
struct BuildContext {
    spec: IndicatorSpec,
    knowledge_context: Option<String>,
    implementation_context: Option<String>,
    reusable_source: Option<String>,
    reusable_tests: Option<String>,
}

/// Runs the indicator workflow:
/// Interpreter -> optional BabelAgent -> specIndicator -> memory -> specBuilder
/// -> visualBuilder -> save.
pub(crate) async fn run(
    llm: &AiClient,
    user_prompt: &str,
    conversation_context: &[ConversationMessage],
    output_dir: &Path,
    output_dir_is_indicator_directory: bool,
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
        Some(format!("prompt={} characters", user_prompt.chars().count())),
        None,
        None,
    );

    let result = run_pipeline(
        llm,
        user_prompt,
        conversation_context,
        output_dir,
        output_dir_is_indicator_directory,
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

async fn run_pipeline(
    llm: &AiClient,
    user_prompt: &str,
    conversation_context: &[ConversationMessage],
    output_dir: &Path,
    output_dir_is_indicator_directory: bool,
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

    // 1. Reject unrelated or underspecified requests before doing generation.
    eprintln!("[indicator-agent] master dispatching to Interpreter");
    let (mut resolved_brief, indicator_code) = match interpreter::interpret(
        llm,
        user_prompt,
        conversation_context,
        session,
    )
    .await?
    {
        Interpretation::Reject { reason } => {
            eprintln!(
                "[indicator-agent] Interpreter rejected request (reason={} characters, elapsed={:.1}s)",
                reason.chars().count(),
                started.elapsed().as_secs_f64()
            );
            return Ok(RunOutcome::Rejected { reason });
        }
        Interpretation::Accept {
            resolved_brief,
            indicator_code,
        } => (resolved_brief, indicator_code),
    };
    if indicator_code {
        eprintln!(
            "[indicator-agent] Interpreter identified indicator source code; master dispatching to BabelAgent"
        );
        let translations =
            babel_agent::translate_twice(llm, user_prompt, &resolved_brief, session).await?;
        resolved_brief.push_str(&format!(
            "\n\nBabelAgent Python translations (supplemental context; preserve the indicator requirements above):\n\
             \nTranslation 1:\n```python\n{}\n```\n\
             \nTranslation 2:\n```python\n{}\n```",
            translations.first, translations.second
        ));
    }
    eprintln!(
        "[indicator-agent] Interpreter accepted (resolved brief={} characters); dispatching to specIndicator",
        resolved_brief.chars().count()
    );

    // 2. Expand the accepted request into the validated calculation contract
    //    and prepare optional memory context for the implementation stage.
    let context = prepare_build_context(
        llm,
        user_prompt,
        &resolved_brief,
        output_dir,
        output_dir_is_indicator_directory,
        debug_save_spec,
        memory_admin,
        session,
    )
    .await?;

    // 3. Generate and validate the implementation before creating output files.
    build_validate_and_save(
        llm,
        &resolved_brief,
        output_dir,
        output_dir_is_indicator_directory,
        context,
        memory_admin,
        session,
        started,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn prepare_build_context(
    llm: &AiClient,
    user_prompt: &str,
    resolved_brief: &str,
    output_dir: &Path,
    output_dir_is_indicator_directory: bool,
    debug_save_spec: bool,
    memory_admin: Option<&MemoryAdmin>,
    session: &SessionLogger,
) -> Result<BuildContext> {
    let mut spec = spec_indicator::expand(llm, user_prompt, resolved_brief, session).await?;
    eprintln!(
        "[indicator-agent] specIndicator produced {} ({} inputs, {} parameters, {} algorithm steps, {} edge cases, {} test properties)",
        spec.name,
        spec.inputs.len(),
        spec.parameters.len(),
        spec.algorithm.len(),
        spec.edge_cases.len(),
        spec.properties_to_test.len(),
    );

    let mut reusable_source = None;
    let mut reusable_tests = None;
    let mut implementation_context = None;

    // 2a. Reuse an exact successful implementation or provide a similar one
    //     only as untrusted context for code generation.
    if let Some(memory_admin) = memory_admin {
        match memory_admin.retrieve_implementation(&spec, session).await {
            Ok(Some(implementation)) if implementation.exact_contract_match => {
                eprintln!(
                    "[indicator-agent] implementation_memory found a compatible successful implementation for {}",
                    spec.name
                );
                let visual_specification = spec.visual_specification.clone();
                spec = implementation.spec;
                spec.visual_specification = visual_specification;
                reusable_source = Some(implementation.source);
                reusable_tests = Some(implementation.tests);
            }
            Ok(Some(implementation)) => {
                let source_excerpt = implementation
                    .source
                    .chars()
                    .take(12_000)
                    .collect::<String>();
                implementation_context = Some(format!(
                    "Previous specification:\n{}\n\nPrevious implementation (reference only):\n{}",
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

    let saved_spec = if output_dir_is_indicator_directory {
        spec_builder::save_expanded_spec_directly_if_enabled(output_dir, &spec, debug_save_spec)?
    } else {
        spec_builder::save_expanded_spec_if_enabled(output_dir, &spec, debug_save_spec)?
    };
    if let Some(path) = saved_spec {
        eprintln!(
            "specIndicator debug specification saved: {}",
            path.display()
        );
    }

    // 2b. Retrieve curated code examples. Memory is optional and failures do
    //     not prevent the workflow from proceeding.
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

    Ok(BuildContext {
        spec,
        knowledge_context,
        implementation_context,
        reusable_source,
        reusable_tests,
    })
}

#[allow(clippy::too_many_arguments)]
async fn build_validate_and_save(
    llm: &AiClient,
    resolved_brief: &str,
    output_dir: &Path,
    output_dir_is_indicator_directory: bool,
    context: BuildContext,
    memory_admin: Option<&MemoryAdmin>,
    session: &SessionLogger,
    started: Instant,
) -> Result<RunOutcome> {
    eprintln!("[indicator-agent] master dispatching to specBuilder");
    let reusable_artifacts = context
        .reusable_source
        .as_deref()
        .zip(context.reusable_tests.as_deref());

    match spec_builder::build_and_test(
        llm,
        &context.spec,
        context.knowledge_context.as_deref(),
        context.implementation_context.as_deref(),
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
            // 4. Preview generation is non-critical: visualBuilder supplies a
            //    default style if the model call fails.
            eprintln!(
                "[indicator-agent] specBuilder passed after {attempts} attempt(s); dispatching to visualBuilder"
            );
            let visual_output =
                visual_builder::build_index_html(llm, &validated_spec, resolved_brief, session)
                    .await;
            let visualization_json = format!(
                "{}\n",
                serde_json::to_string_pretty(&visual_output.instructions)
                    .context("could not serialize visualization instructions")?
            );
            eprintln!(
                "[indicator-agent] visualBuilder created index.html ({} characters); saving artifacts",
                visual_output.index_html.chars().count()
            );

            // 5. Persist validated artifacts, then promote them to experience
            //    memory. A memory write failure does not invalidate the output.
            let paths = if output_dir_is_indicator_directory {
                spec_builder::save_artifacts_directly(
                    output_dir,
                    &validated_spec.name,
                    &source,
                    &javascript,
                    &tests,
                    &package_json,
                    &visual_output.index_html,
                    &visualization_json,
                )?
            } else {
                spec_builder::save_artifacts(
                    output_dir,
                    &validated_spec.name,
                    &source,
                    &javascript,
                    &tests,
                    &package_json,
                    &visual_output.index_html,
                    &visualization_json,
                )?
            };

            if let Some(memory_admin) = memory_admin
                && let Err(error) = memory_admin
                    .store_successful_implementation(&validated_spec, &source, &tests, session)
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
                "[indicator-agent] indicator artifacts saved and validated (code={}, tests={}, preview={}, visualization={}, total_elapsed={:.1}s)",
                paths.source.display(),
                paths.tests.display(),
                paths.index.display(),
                paths.visualization_instructions.display(),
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
                "Could not validate the indicator after {attempts} attempts. Last error:\n{details}"
            )
        }
    }
}
