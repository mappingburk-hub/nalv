//! User configuration, loaded from a TOML file. Every field is optional.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub window: Window,
    pub font: Font,
    pub terminal: Terminal,
    pub ai: Ai,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Window {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Font {
    /// Font family name. Empty means the system monospace font.
    pub family: String,
    /// Size in logical pixels.
    pub size: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terminal {
    /// Program to run. Empty means the user's default shell.
    pub shell: String,
    pub args: Vec<String>,
    pub scrollback: usize,
    pub theme: String,
    /// macOS only: send Option as Meta instead of typing characters.
    pub option_as_meta: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ai {
    pub enabled: bool,
    /// Provider selected when the AI panel opens: "ollama" or "cloud".
    pub provider: String,
    pub ollama: Ollama,
    pub cloud: Cloud,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ollama {
    pub url: String,
    pub model: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cloud {
    /// API flavour: "openai" (any OpenAI-compatible service) or "anthropic".
    pub api: String,
    pub url: String,
    pub model: String,
    /// Name of the environment variable that holds the API key.
    pub api_key_env: String,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            width: 960,
            height: 600,
        }
    }
}

impl Default for Font {
    fn default() -> Self {
        Self {
            family: String::new(),
            size: 14.0,
        }
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            shell: String::new(),
            args: Vec::new(),
            scrollback: 10_000,
            theme: "nalv-dark".into(),
            option_as_meta: false,
        }
    }
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: "ollama".into(),
            ollama: Ollama::default(),
            cloud: Cloud::default(),
        }
    }
}

impl Default for Ollama {
    fn default() -> Self {
        Self {
            url: "http://localhost:11434".into(),
            model: "llama3.2".into(),
        }
    }
}

impl Default for Cloud {
    fn default() -> Self {
        Self {
            api: "openai".into(),
            url: "https://api.openai.com/v1".into(),
            model: String::new(),
            api_key_env: "NALV_API_KEY".into(),
        }
    }
}

pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("nalv").join("config.toml"))
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut config: Self = toml::from_str(text)?;
        config.font.size = config.font.size.clamp(6.0, 72.0);
        config.terminal.scrollback = config.terminal.scrollback.min(100_000);
        Ok(config)
    }

    /// Load the file, falling back to defaults. Returns a warning to show the user
    /// when the file exists but cannot be used.
    pub fn load(path: Option<&Path>) -> (Self, Option<String>) {
        let explicit = path.is_some();
        let Some(path) = path.map(Path::to_path_buf).or_else(default_path) else {
            return (Self::default(), None);
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match Self::parse(&text) {
                Ok(config) => (config, None),
                Err(e) => (
                    Self::default(),
                    Some(format!("Invalid config {}:\n{e}", path.display())),
                ),
            },
            Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => {
                (Self::default(), None)
            }
            Err(e) => (
                Self::default(),
                Some(format!("Cannot read {}: {e}", path.display())),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.font.size, 14.0);
        assert_eq!(c.ai.provider, "ollama");
    }

    #[test]
    fn partial_file_and_clamping() {
        let c = Config::parse("[font]\nsize = 500.0\n").unwrap();
        assert_eq!(c.font.size, 72.0);
        assert_eq!(c.window.width, 960);
    }

    #[test]
    fn unknown_keys_are_reported() {
        assert!(Config::parse("[font]\nsiez = 12.0\n").is_err());
    }

    #[test]
    fn example_config_is_valid() {
        Config::parse(include_str!("../config.example.toml")).unwrap();
    }
}
