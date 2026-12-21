mod config;
mod llm;
mod master;
mod subagents;

use anyhow::{Context, Result};
use std::{env, io::Read};

#[tokio::main]
async fn main() -> Result<()> {
    eprintln!("[indicator-agent] starting");
    let prompt = match env::args().skip(1).collect::<Vec<_>>().join(" ").trim() {
        "" => {
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .context("no se pudo leer el prompt desde stdin")?;
            input
        }
        prompt => prompt.to_owned(),
    };

    if prompt.trim().is_empty() {
        anyhow::bail!("Escribe una especificación breve del indicador.");
    }

    let config = config::Config::from_env()?;
    let llm = llm::LlmClient::from_env()?;

    match master::run(&llm, &prompt, &config.output_dir, config.debug_save_spec).await? {
        master::RunOutcome::Rejected { reason } => {
            println!("Solicitud rechazada: {reason}");
        }
        master::RunOutcome::Created {
            source_path,
            test_path,
            attempts,
        } => {
            println!("Indicador generado y probado correctamente.");
            println!("Código: {}", source_path.display());
            println!("Tests:  {}", test_path.display());
            println!("Intentos: {attempts}");
        }
    }

    Ok(())
}
