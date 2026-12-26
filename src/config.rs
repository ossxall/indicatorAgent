use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    env, fs,
    path::{Component, Path, PathBuf},
};

const DEFAULT_EMBEDDING_ENDPOINT: &str = "https://opencode.ai/inference/openai/v1/embeddings";
const DEFAULT_EMBEDDING_MODEL: &str = "qwen3-embedding-8b";
const DEFAULT_EMBEDDING_REVISION: &str = "opencode-current";
const DEFAULT_EMBEDDING_DIMENSIONS: usize = 4096;
const DEFAULT_OPENCODE_SERVER_MODEL: &str = "opencode/deepseek-v4.1-flash";
const DEFAULT_OPENCODE_BINARY: &str = "opencode";
const DEFAULT_OPENCODE_AGENT: &str = "build";
const DEFAULT_OPENCODE_TIMEOUT_SECONDS: u64 = 3_600;
const DEFAULT_OPENCODE_STARTUP_TIMEOUT_SECONDS: u64 = 30;

pub(crate) struct Config {
    pub(crate) chat: ChatConfig,
    pub(crate) memory: MemoryConfig,
    pub(crate) opencode_server: OpenCodeServerConfig,
}

#[derive(Clone)]
pub(crate) struct OpenCodeServerConfig {
    pub(crate) server_url: Option<String>,
    pub(crate) server_password: Option<String>,
    pub(crate) binary: String,
    pub(crate) agent: String,
    pub(crate) model: String,
    pub(crate) timeout_seconds: u64,
    pub(crate) startup_timeout_seconds: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub(crate) struct ChatConfig {
    pub(crate) provider: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) timeout_seconds: u64,
    pub(crate) token_budgets: TokenBudgets,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub(crate) struct TokenBudgets {
    pub(crate) default_max_output_tokens: u32,
    pub(crate) spec_indicator_max_output_tokens: u32,
    pub(crate) babel_agent_max_output_tokens: u32,
    pub(crate) default_reasoning_max_tokens: u32,
    pub(crate) retry_reasoning_max_tokens: u32,
    pub(crate) spec_indicator_reasoning_max_tokens: u32,
    pub(crate) spec_indicator_retry_reasoning_max_tokens: u32,
    pub(crate) openrouter_max_output_tokens: u32,
}

impl TokenBudgets {
    fn validate(&self) -> Result<()> {
        for (name, value) in [
            (
                "chat.token_budgets.default_max_output_tokens",
                self.default_max_output_tokens,
            ),
            (
                "chat.token_budgets.spec_indicator_max_output_tokens",
                self.spec_indicator_max_output_tokens,
            ),
            (
                "chat.token_budgets.babel_agent_max_output_tokens",
                self.babel_agent_max_output_tokens,
            ),
            (
                "chat.token_budgets.default_reasoning_max_tokens",
                self.default_reasoning_max_tokens,
            ),
            (
                "chat.token_budgets.retry_reasoning_max_tokens",
                self.retry_reasoning_max_tokens,
            ),
            (
                "chat.token_budgets.spec_indicator_reasoning_max_tokens",
                self.spec_indicator_reasoning_max_tokens,
            ),
            (
                "chat.token_budgets.spec_indicator_retry_reasoning_max_tokens",
                self.spec_indicator_retry_reasoning_max_tokens,
            ),
            (
                "chat.token_budgets.openrouter_max_output_tokens",
                self.openrouter_max_output_tokens,
            ),
        ] {
            if value == 0 {
                bail!("{name} must be greater than zero");
            }
        }
        Ok(())
    }
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            timeout_seconds: 1_800,
            token_budgets: TokenBudgets::default(),
        }
    }
}

impl Default for TokenBudgets {
    fn default() -> Self {
        Self {
            default_max_output_tokens: 8_192,
            spec_indicator_max_output_tokens: 65_536,
            babel_agent_max_output_tokens: 16_384,
            default_reasoning_max_tokens: 4_096,
            retry_reasoning_max_tokens: 1_024,
            spec_indicator_reasoning_max_tokens: 4_096,
            spec_indicator_retry_reasoning_max_tokens: 2_048,
            openrouter_max_output_tokens: 16_384,
        }
    }
}

#[derive(Clone)]
pub(crate) struct MemoryConfig {
    pub(crate) embedding_endpoint: String,
    pub(crate) embedding_model_id: String,
    pub(crate) embedding_model_revision: String,
    pub(crate) embedding_dimensions: usize,
    pub(crate) embedding_timeout_seconds: u64,
    pub(crate) database_path: PathBuf,
    pub(crate) implementation_memory_database_path: PathBuf,
    pub(crate) implementation_memory_enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileConfig {
    chat: ChatConfig,
    implementation_memory: ImplementationMemoryConfig,
    opencode_server: OpenCodeServerFileConfig,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct ImplementationMemoryConfig {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct OpenCodeServerFileConfig {
    url: Option<String>,
    binary: String,
    agent: String,
    model: String,
    timeout_seconds: u64,
    startup_timeout_seconds: u64,
}

impl Default for ImplementationMemoryConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for OpenCodeServerFileConfig {
    fn default() -> Self {
        Self {
            url: None,
            binary: DEFAULT_OPENCODE_BINARY.to_owned(),
            agent: DEFAULT_OPENCODE_AGENT.to_owned(),
            model: DEFAULT_OPENCODE_SERVER_MODEL.to_owned(),
            timeout_seconds: DEFAULT_OPENCODE_TIMEOUT_SECONDS,
            startup_timeout_seconds: DEFAULT_OPENCODE_STARTUP_TIMEOUT_SECONDS,
        }
    }
}

impl Config {
    pub(crate) fn from_env() -> Result<Self> {
        let file_config = read_file_config()?;
        if file_config.chat.timeout_seconds == 0 {
            bail!("chat.timeout_seconds must be greater than zero");
        }
        file_config.chat.token_budgets.validate()?;
        let implementation_memory_enabled =
            implementation_memory_enabled_from_config(file_config.implementation_memory.enabled)?;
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
            "INDICATOR_AGENT_EMBEDDING_DIMENSIONS must be a positive integer",
        )?;
        if embedding_dimensions == 0 {
            bail!("INDICATOR_AGENT_EMBEDDING_DIMENSIONS must be greater than zero");
        }
        if embedding_dimensions > i32::MAX as usize {
            bail!("INDICATOR_AGENT_EMBEDDING_DIMENSIONS exceeds the maximum supported by LanceDB");
        }
        let embedding_timeout_seconds = env_parse(
            "INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS",
            30u64,
            "INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS must be a positive integer",
        )?;
        if embedding_timeout_seconds == 0 {
            bail!("INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS must be greater than zero");
        }
        let database_path = env::var_os("INDICATOR_AGENT_KNOWLEDGE_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("data")
                    .join("knowledge.lancedb")
            });
        let implementation_memory_database_path =
            env::var_os("INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("data")
                        .join("implementation_memory.lancedb")
                });
        if same_path(&database_path, &implementation_memory_database_path) {
            bail!(
                "INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB must differ from INDICATOR_AGENT_KNOWLEDGE_DB"
            );
        }
        let opencode_server_url = optional_env_string("INDICATOR_AGENT_OPENCODE_SERVER_URL")?
            .or(file_config.opencode_server.url.clone());
        let opencode_server_password =
            optional_env_string("INDICATOR_AGENT_OPENCODE_SERVER_PASSWORD")?;
        let opencode_server_binary = env_string(
            "INDICATOR_AGENT_OPENCODE_BINARY",
            &file_config.opencode_server.binary,
        )?;
        let opencode_agent = env_string(
            "INDICATOR_AGENT_OPENCODE_AGENT",
            &file_config.opencode_server.agent,
        )?;
        let opencode_model = env_string(
            "INDICATOR_AGENT_OPENCODE_MODEL",
            &file_config.opencode_server.model,
        )?;
        let opencode_timeout_seconds = env_parse(
            "INDICATOR_AGENT_OPENCODE_TIMEOUT_SECONDS",
            file_config.opencode_server.timeout_seconds,
            "opencode_server.timeout_seconds must be a positive integer",
        )?;
        if opencode_timeout_seconds == 0 {
            bail!("opencode_server.timeout_seconds must be greater than zero");
        }
        let opencode_startup_timeout_seconds = env_parse(
            "INDICATOR_AGENT_OPENCODE_STARTUP_TIMEOUT_SECONDS",
            file_config.opencode_server.startup_timeout_seconds,
            "opencode_server.startup_timeout_seconds must be a positive integer",
        )?;
        if opencode_startup_timeout_seconds == 0 {
            bail!("opencode_server.startup_timeout_seconds must be greater than zero");
        }
        for (value, key) in [
            (opencode_server_binary.as_str(), "opencode_server.binary"),
            (opencode_agent.as_str(), "opencode_server.agent"),
            (opencode_model.as_str(), "opencode_server.model"),
        ] {
            if value.trim().is_empty() {
                bail!("{key} must not be empty");
            }
        }
        if opencode_server_url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            bail!("opencode_server.url must not be empty");
        }

        Ok(Self {
            chat: file_config.chat,
            memory: MemoryConfig {
                embedding_endpoint,
                embedding_model_id,
                embedding_model_revision,
                embedding_dimensions,
                embedding_timeout_seconds,
                database_path,
                implementation_memory_database_path,
                implementation_memory_enabled,
            },
            opencode_server: OpenCodeServerConfig {
                server_url: opencode_server_url,
                server_password: opencode_server_password,
                binary: opencode_server_binary,
                agent: opencode_agent,
                model: opencode_model,
                timeout_seconds: opencode_timeout_seconds,
                startup_timeout_seconds: opencode_startup_timeout_seconds,
            },
        })
    }

    pub(crate) fn summary(&self) -> String {
        format!(
            "  - knowledge_database: {}\n  - implementation_memory_database: {}\n  - implementation_memory_enabled: {}\n  - embedding_model: {}\n  - embedding_revision: {}\n  - embedding_dimensions: {}\n  - embedding_timeout_seconds: {}\n  - opencode_server_mode: {}\n  - opencode_binary: {}\n  - opencode_agent: {}\n  - opencode_model: {}\n  - opencode_timeout_seconds: {}",
            self.memory.database_path.display(),
            self.memory.implementation_memory_database_path.display(),
            self.memory.implementation_memory_enabled,
            self.memory.embedding_model_id,
            self.memory.embedding_model_revision,
            self.memory.embedding_dimensions,
            self.memory.embedding_timeout_seconds,
            if self.opencode_server.server_url.is_some() {
                "configured"
            } else {
                "managed-local"
            },
            self.opencode_server.binary,
            self.opencode_server.agent,
            self.opencode_server.model,
            self.opencode_server.timeout_seconds
        )
    }
}

fn read_file_config() -> Result<FileConfig> {
    let config_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config.yaml");
    let file_config = match fs::read_to_string(&config_path) {
        Ok(contents) => serde_yaml_ng::from_str::<FileConfig>(&contents)
            .with_context(|| format!("could not parse {}", config_path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", config_path.display()));
        }
    };
    Ok(file_config)
}

fn implementation_memory_enabled_from_config(configured_enabled: bool) -> Result<bool> {
    match env::var("INDICATOR_AGENT_IMPLEMENTATION_MEMORY_ENABLED") {
        Ok(value) => parse_bool(&value).with_context(
            || "INDICATOR_AGENT_IMPLEMENTATION_MEMORY_ENABLED must be true/false, yes/no, on/off, or 1/0",
        ),
        Err(env::VarError::NotPresent) => Ok(configured_enabled),
        Err(error) => Err(error).context("could not read INDICATOR_AGENT_IMPLEMENTATION_MEMORY_ENABLED"),
    }
}

pub(crate) fn same_path(first: &Path, second: &Path) -> bool {
    let normalize = |path: &Path| {
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            env::current_dir().unwrap_or_default().join(path)
        };
        let mut normalized = PathBuf::new();
        for component in absolute.components() {
            match component {
                Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
                Component::RootDir => normalized.push(component.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::Normal(part) => normalized.push(part),
            }
        }
        normalized
    };
    let first = normalize(first);
    let second = normalize(second);
    first == second
        || matches!(
            (first.canonicalize(), second.canonicalize()),
            (Ok(first), Ok(second)) if first == second
        )
}

fn env_string(name: &str, default: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        Ok(_) => bail!("{name} must not be empty"),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

fn optional_env_string(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) => bail!("{name} must not be empty"),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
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
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => bail!("invalid boolean value"),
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
    fn implementation_memory_is_enabled_by_default_and_can_be_disabled_in_yaml() {
        let defaults: FileConfig = serde_yaml_ng::from_str("{}").unwrap();
        let disabled: FileConfig =
            serde_yaml_ng::from_str("implementation_memory:\n  enabled: false\n").unwrap();

        assert!(defaults.implementation_memory.enabled);
        assert!(!disabled.implementation_memory.enabled);
    }

    #[test]
    fn parses_chat_provider_and_model_from_yaml() {
        let config: FileConfig = serde_yaml_ng::from_str(
            "chat:\n  provider: openrouter\n  model: openai/gpt-4.1\n  timeout_seconds: 300\n",
        )
        .unwrap();

        assert_eq!(config.chat.provider.as_deref(), Some("openrouter"));
        assert_eq!(config.chat.model.as_deref(), Some("openai/gpt-4.1"));
        assert_eq!(config.chat.timeout_seconds, 300);
    }

    #[test]
    fn parses_chat_token_budgets_and_defaults_omitted_values() {
        let config: FileConfig = serde_yaml_ng::from_str(
            "chat:\n  token_budgets:\n    spec_indicator_max_output_tokens: 20000\n",
        )
        .unwrap();

        assert_eq!(
            config.chat.token_budgets.spec_indicator_max_output_tokens,
            20_000
        );
        assert_eq!(config.chat.token_budgets.default_max_output_tokens, 8_192);
        assert_eq!(
            config.chat.token_budgets.openrouter_max_output_tokens,
            16_384
        );
    }

    #[test]
    fn rejects_zero_chat_token_budgets() {
        let config: FileConfig =
            serde_yaml_ng::from_str("chat:\n  token_budgets:\n    default_max_output_tokens: 0\n")
                .unwrap();

        assert!(
            config
                .chat
                .token_budgets
                .validate()
                .unwrap_err()
                .to_string()
                .contains("chat.token_budgets.default_max_output_tokens")
        );
    }

    #[test]
    fn chat_timeout_defaults_to_thirty_minutes() {
        let config: FileConfig = serde_yaml_ng::from_str("{}").unwrap();

        assert_eq!(config.chat.timeout_seconds, 1_800);
    }

    #[test]
    fn opencode_server_settings_default_to_the_local_builder_configuration() {
        let config: FileConfig = serde_yaml_ng::from_str("{}").unwrap();

        assert_eq!(config.opencode_server.url, None);
        assert_eq!(config.opencode_server.binary, "opencode");
        assert_eq!(config.opencode_server.agent, "build");
        assert_eq!(config.opencode_server.model, "opencode/deepseek-v4.1-flash");
        assert_eq!(config.opencode_server.timeout_seconds, 3_600);
        assert_eq!(config.opencode_server.startup_timeout_seconds, 30);
    }

    #[test]
    fn parses_opencode_server_settings_from_yaml() {
        let config: FileConfig = serde_yaml_ng::from_str(
            "opencode_server:\n  url: http://127.0.0.1:4096\n  binary: /usr/local/bin/opencode\n  agent: builder\n  model: provider/model#variant\n  timeout_seconds: 900\n  startup_timeout_seconds: 45\n",
        )
        .unwrap();

        assert_eq!(
            config.opencode_server.url.as_deref(),
            Some("http://127.0.0.1:4096")
        );
        assert_eq!(config.opencode_server.binary, "/usr/local/bin/opencode");
        assert_eq!(config.opencode_server.agent, "builder");
        assert_eq!(config.opencode_server.model, "provider/model#variant");
        assert_eq!(config.opencode_server.timeout_seconds, 900);
        assert_eq!(config.opencode_server.startup_timeout_seconds, 45);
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

    #[test]
    fn detects_database_paths_that_resolve_to_the_same_location() {
        assert!(same_path(
            Path::new("/tmp/indicator-agent/../memory.lancedb"),
            Path::new("/tmp/memory.lancedb")
        ));
        let root = std::env::current_dir().unwrap();
        assert!(same_path(Path::new("."), &root));
    }
}
