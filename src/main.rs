mod config;
mod llm;
mod master;
mod subagents;

use anyhow::{Context, Result};
use std::{env, io::Read, time::Instant};

#[tokio::main]
async fn main() -> Result<()> {
    let started = Instant::now();
    eprintln!("[indicator-agent] starting");
    let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
    let prompt = match args.trim() {
        "" => {
            eprintln!("[indicator-agent] reading prompt from stdin");
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .context("no se pudo leer el prompt desde stdin")?;
            input
        }
        prompt => prompt.to_owned(),
    };

    if prompt.trim().is_empty() {
        eprintln!("[indicator-agent] request stopped: prompt is empty");
        anyhow::bail!("Escribe una especificación breve del indicador.");
    }
    eprintln!(
        "[indicator-agent] prompt received ({} characters)",
        prompt.chars().count()
    );

    let config = config::Config::from_env()?;
    eprintln!(
        "[indicator-agent] configuration loaded (output_dir={}, save_spec={})",
        config.output_dir.display(),
        config.debug_save_spec
    );
    let llm = llm::LlmClient::from_env()?;

    let outcome = match master::run(&llm, &prompt, &config.output_dir, config.debug_save_spec).await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!(
                "[indicator-agent] request failed after {:.1}s: {error:#}",
                started.elapsed().as_secs_f64()
            );
            return Err(error);
        }
    };

    match outcome {
        master::RunOutcome::Rejected { reason } => {
            eprintln!(
                "[indicator-agent] request rejected after {:.1}s",
                started.elapsed().as_secs_f64()
            );
            println!("Solicitud rechazada: {reason}");
        }
        master::RunOutcome::Created {
            source_path,
            javascript_path,
            test_path,
            index_path,
            attempts,
        } => {
            eprintln!(
                "[indicator-agent] request completed successfully in {:.1}s (attempts={attempts})",
                started.elapsed().as_secs_f64()
            );
            println!("Indicador generado y probado correctamente.");
            println!("Código: {}", source_path.display());
            println!("JS:     {}", javascript_path.display());
            println!("Tests:  {}", test_path.display());
            println!("Vista:  {}", index_path.display());
            println!("Intentos: {attempts}");
        }
    }

    Ok(())
}
