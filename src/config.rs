use anyhow::{Context, Result, bail};
use std::{env, path::PathBuf};

pub(crate) struct Config {
    pub(crate) output_dir: PathBuf,
    pub(crate) debug_save_spec: bool,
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
        Ok(Self {
            output_dir,
            debug_save_spec,
        })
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
}
