use anyhow::{Context, Result, bail};
use std::{env, path::PathBuf};

const DEFAULT_EMBEDDING_ENDPOINT: &str = "https://opencode.ai/inference/openai/v1/embeddings";
const DEFAULT_EMBEDDING_MODEL: &str = "qwen3-embedding-8b";
const DEFAULT_EMBEDDING_REVISION: &str = "opencode-current";
const DEFAULT_EMBEDDING_DIMENSIONS: usize = 4096;

pub(crate) struct Config {
    pub(crate) output_dir: PathBuf,
    pub(crate) debug_save_spec: bool,
    pub(crate) memory: MemoryConfig,
}

#[derive(Clone)]
pub(crate) struct MemoryConfig {
    pub(crate) embedding_endpoint: String,
    pub(crate) embedding_model_id: String,
    pub(crate) embedding_model_revision: String,
    pub(crate) embedding_dimensions: usize,
    pub(crate) embedding_timeout_seconds: u64,
    pub(crate) database_path: PathBuf,
}

impl Config {
    pub(crate) fn from_env() -> Result<Self> {
        let output_dir = env::var_os("INDICATOR_AGENT_OUTPUT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| "generated_indicators".into());
        let debug_save_spec = match env::var("INDICATOR_AGENT_DEBUG_SAVE_SPEC") {
            Ok(value) => parse_bool(&value).with_context(
                || "INDICATOR_AGENT_DEBUG_SAVE_SPEC debe ser true/false, yes/no, on/off o 1/0",
            )?,
            Err(env::VarError::NotPresent) => false,
            Err(error) => {
                return Err(error).context("no se pudo leer INDICATOR_AGENT_DEBUG_SAVE_SPEC");
            }
        };
        let embedding_endpoint = env_string(
            "INDICATOR_AGENT_EMBEDDING_ENDPOINT",
            DEFAULT_EMBEDDING_ENDPOINT,
        )?;
        let embedding_model_id =
            env_string("INDICATOR_AGENT_EMBEDDING_MODEL", DEFAULT_EMBEDDING_MODEL)?;
        let embedding_model_revision = env_string(
            "INDICATOR_AGENT_EMBEDDING_REVISION",
            DEFAULT_EMBEDDING_REVISION,
        )?;
        let embedding_dimensions = env_parse(
            "INDICATOR_AGENT_EMBEDDING_DIMENSIONS",
            DEFAULT_EMBEDDING_DIMENSIONS,
            "INDICATOR_AGENT_EMBEDDING_DIMENSIONS debe ser un entero positivo",
        )?;
        if embedding_dimensions == 0 {
            bail!("INDICATOR_AGENT_EMBEDDING_DIMENSIONS debe ser mayor que cero");
        }
        if embedding_dimensions > i32::MAX as usize {
            bail!("INDICATOR_AGENT_EMBEDDING_DIMENSIONS excede el máximo admitido por LanceDB");
        }
        let embedding_timeout_seconds = env_parse(
            "INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS",
            30u64,
            "INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS debe ser un entero positivo",
        )?;
        if embedding_timeout_seconds == 0 {
            bail!("INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS debe ser mayor que cero");
        }
        let database_path = env::var_os("INDICATOR_AGENT_KNOWLEDGE_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("data")
                    .join("knowledge.lancedb")
            });
        Ok(Self {
            output_dir,
            debug_save_spec,
            memory: MemoryConfig {
                embedding_endpoint,
                embedding_model_id,
                embedding_model_revision,
                embedding_dimensions,
                embedding_timeout_seconds,
                database_path,
            },
        })
    }
}

fn env_string(name: &str, default: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        Ok(_) => bail!("{name} no puede estar vacío"),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(error) => Err(error).with_context(|| format!("no se pudo leer {name}")),
    }
}

fn env_parse<T>(name: &str, default: T, error_message: &str) -> Result<T>
where
    T: std::str::FromStr,
{
    match env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| anyhow::anyhow!(error_message.to_owned())),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error).with_context(|| format!("no se pudo leer {name}")),
    }
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => bail!("valor booleano no válido"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debug_toggle_values() {
        for enabled in ["true", "YES", "on", "1"] {
            assert!(parse_bool(enabled).unwrap(), "{enabled}");
        }
        for disabled in ["false", "NO", "off", "0"] {
            assert!(!parse_bool(disabled).unwrap(), "{disabled}");
        }
        assert!(parse_bool("sometimes").is_err());
    }

    #[test]
    fn embedding_defaults_match_example_configuration() {
        assert_eq!(
            DEFAULT_EMBEDDING_ENDPOINT,
            "https://opencode.ai/inference/openai/v1/embeddings"
        );
        assert_eq!(DEFAULT_EMBEDDING_MODEL, "qwen3-embedding-8b");
        assert_eq!(DEFAULT_EMBEDDING_REVISION, "opencode-current");
        assert_eq!(DEFAULT_EMBEDDING_DIMENSIONS, 4096);
    }
}
