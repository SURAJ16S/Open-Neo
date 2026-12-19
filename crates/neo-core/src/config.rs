//! Layered configuration: defaults → user TOML file → environment (master plan §28).
//! Models are config, never code (master plan §2), so swapping them needs no rebuild.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("invalid value for {key}: {value}")]
    Env { key: String, value: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// OpenAI-compatible or Ollama base URL. Local by default.
    pub base_url: String,
    /// T1 fast model: chit-chat, single tool calls.
    pub fast_model: String,
    /// T2 main model: multi-step tasks. Loaded on demand.
    pub main_model: String,
    pub temperature: f32,
    pub max_tokens: u32,
    pub request_timeout_ms: u64,
    /// Keep the fast model resident this long after use (Ollama keep_alive).
    pub keep_alive: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:11434".into(),
            // The non-thinking build: plain `qwen3:4b` now resolves to the 2507 Thinking model,
            // which reasons out loud even with `think: false` (found on first live run).
            fast_model: "qwen3:4b-instruct".into(),
            main_model: "qwen3:4b-instruct".into(),
            temperature: 0.4,
            max_tokens: 512,
            request_timeout_ms: 120_000,
            keep_alive: "30m".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonaConfig {
    pub name: String,
    /// "concise", "butler", "friendly".
    pub style: String,
}

impl Default for PersonaConfig {
    fn default() -> Self {
        Self {
            name: "Neo".into(),
            style: "concise".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    /// Never call cloud models or remote APIs.
    pub local_only: bool,
    /// Hard cap on agent steps per user turn (cost/latency governor, §6.2).
    pub max_agent_steps: u32,
    /// Default per-tool timeout when the manifest gives none.
    pub tool_timeout_ms: u64,
    /// Roots the file tools may read.
    pub fs_read_roots: Vec<PathBuf>,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        let home = home_dir();
        Self {
            local_only: true,
            max_agent_steps: 6,
            tool_timeout_ms: 10_000,
            fs_read_roots: ["Documents", "Downloads", "Desktop"]
                .iter()
                .map(|d| home.join(d))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NeoConfig {
    /// Where Neo keeps memory, audit log, notes, timers.
    pub data_dir: PathBuf,
    pub llm: LlmConfig,
    pub persona: PersonaConfig,
    pub safety: SafetyConfig,
}

impl Default for NeoConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            llm: LlmConfig::default(),
            persona: PersonaConfig::default(),
            safety: SafetyConfig::default(),
        }
    }
}

impl NeoConfig {
    /// Defaults, overlaid by `path` if it exists, overlaid by `NEO_*` env vars.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let mut cfg = match path {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(p).map_err(|source| ConfigError::Io {
                    path: p.into(),
                    source,
                })?;
                Self::from_toml(&text).map_err(|e| ConfigError::Parse {
                    path: p.into(),
                    source: Box::new(e),
                })?
            }
            _ => Self::default(),
        };
        cfg.apply_env(|k| std::env::var(k).ok())?;
        Ok(cfg)
    }

    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// Default config file location: `<data_dir>/neo.toml`.
    pub fn default_path() -> PathBuf {
        default_data_dir().join("neo.toml")
    }

    /// Apply overrides; `get` is injectable so tests don't touch the real environment.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) -> Result<(), ConfigError> {
        let bad = |key: &str, value: &str| ConfigError::Env {
            key: key.into(),
            value: value.into(),
        };
        if let Some(v) = get("NEO_DATA_DIR") {
            self.data_dir = v.into();
        }
        if let Some(v) = get("NEO_LLM_URL") {
            self.llm.base_url = v;
        }
        if let Some(v) = get("NEO_FAST_MODEL") {
            self.llm.fast_model = v;
        }
        if let Some(v) = get("NEO_MAIN_MODEL") {
            self.llm.main_model = v;
        }
        if let Some(v) = get("NEO_TEMPERATURE") {
            self.llm.temperature = v.parse().map_err(|_| bad("NEO_TEMPERATURE", &v))?;
        }
        if let Some(v) = get("NEO_LOCAL_ONLY") {
            self.safety.local_only = match v.as_str() {
                "1" | "true" | "yes" => true,
                "0" | "false" | "no" => false,
                _ => return Err(bad("NEO_LOCAL_ONLY", &v)),
            };
        }
        Ok(())
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn default_data_dir() -> PathBuf {
    home_dir().join(".neo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_toml_keeps_defaults() {
        let cfg = NeoConfig::from_toml("[llm]\nfast_model = \"gemma4:e4b\"\n").unwrap();
        assert_eq!(cfg.llm.fast_model, "gemma4:e4b");
        assert_eq!(cfg.llm.main_model, LlmConfig::default().main_model);
        assert!(cfg.safety.local_only);
    }

    #[test]
    fn env_overrides_file() {
        let mut cfg = NeoConfig::default();
        cfg.apply_env(|k| match k {
            "NEO_FAST_MODEL" => Some("tiny".into()),
            "NEO_LOCAL_ONLY" => Some("false".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(cfg.llm.fast_model, "tiny");
        assert!(!cfg.safety.local_only);
    }

    #[test]
    fn bad_env_value_is_an_error() {
        let mut cfg = NeoConfig::default();
        let err = cfg
            .apply_env(|k| (k == "NEO_TEMPERATURE").then(|| "hot".into()))
            .unwrap_err();
        assert!(err.to_string().contains("NEO_TEMPERATURE"));
    }

    #[test]
    fn missing_file_gives_defaults() {
        let cfg = NeoConfig::load(Some(Path::new("Z:/definitely/not/here.toml"))).unwrap();
        assert_eq!(cfg.persona.name, "Neo");
    }
}
