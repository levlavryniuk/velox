//! The TOML config file: strict, with file and line in every error.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;

/// The parsed config file.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The default active model.
    pub model: Option<ModelRef>,
    /// The plugin entries, in file order. File order is config order.
    pub plugins: Vec<PluginEntry>,
}

/// One `[[plugin]]` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    /// The plugin id; must equal the id the plugin reports at the handshake.
    pub id: String,
    /// Whether the plugin loads. A disabled entry keeps its place and config.
    pub enabled: bool,
    /// The `[plugin.config]` section as JSON; an empty object when absent.
    pub config: serde_json::Value,
}

/// A model addressed as `provider_id/model_id`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct ModelRef {
    /// The provider id.
    pub provider: String,
    /// The model id; may itself contain slashes.
    pub model: String,
}

impl FromStr for ModelRef {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.split_once('/') {
            Some((provider, model)) if !provider.is_empty() && !model.is_empty() => Ok(Self {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }),
            _ => Err(format!(
                "invalid model `{value}`: expected `provider_id/model_id`"
            )),
        }
    }
}

impl TryFrom<String> for ModelRef {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)
    }
}

/// Why the config could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// There is no file at the path.
    #[error("no config found at {}; see the README for an example", .path.display())]
    NotFound {
        /// The path that was looked up.
        path: PathBuf,
    },
    /// The file exists but could not be read.
    #[error("{}: {source}", .path.display())]
    Read {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The file is not valid config. Unknown keys land here.
    #[error("{}:{line}:{column}: {message}", .path.display())]
    Parse {
        /// The offending file.
        path: PathBuf,
        /// 1-based line.
        line: usize,
        /// 1-based column.
        column: usize,
        /// What is wrong.
        message: String,
    },
    /// The file parsed but holds a value that cannot be used.
    #[error("{}: {message}", .path.display())]
    Invalid {
        /// The offending file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    model: Option<ModelRef>,
    #[serde(default)]
    plugin: Vec<RawPlugin>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlugin {
    id: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    config: toml::Table,
}

fn enabled_by_default() -> bool {
    true
}

impl Config {
    /// Reads and validates the config file at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the file is missing, unreadable, malformed, or has unknown
    /// keys; parse errors carry the file, line and column.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ConfigError::NotFound {
                    path: path.to_owned(),
                });
            }
            Err(error) => {
                return Err(ConfigError::Read {
                    path: path.to_owned(),
                    source: error,
                });
            }
        };
        Self::parse(&source, path)
    }

    fn parse(source: &str, path: &Path) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(source).map_err(|error| {
            let offset = error.span().map_or(0, |span| span.start);
            let (line, column) = line_and_column(source, offset);
            ConfigError::Parse {
                path: path.to_owned(),
                line,
                column,
                message: error.message().to_owned(),
            }
        })?;
        let plugins = raw
            .plugin
            .into_iter()
            .map(|plugin| {
                let config =
                    serde_json::to_value(&plugin.config).map_err(|error| ConfigError::Invalid {
                        path: path.to_owned(),
                        message: format!("plugin `{}`: config: {error}", plugin.id),
                    })?;
                Ok(PluginEntry {
                    id: plugin.id,
                    enabled: plugin.enabled,
                    config,
                })
            })
            .collect::<Result<_, ConfigError>>()?;
        Ok(Self {
            model: raw.model,
            plugins,
        })
    }
}

fn line_and_column(source: &str, offset: usize) -> (usize, usize) {
    let before = source.get(..offset).unwrap_or(source);
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

/// Picks the config file: `--config`, then `VELOX_CONFIG`, then `~/.config/velox/config.toml`.
///
/// Returns `None` only when no override is given and there is no home directory.
#[must_use]
pub fn resolve_config_path(
    flag: Option<PathBuf>,
    env: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    flag.or(env)
        .or_else(|| home.map(|home| home.join(".config/velox/config.toml")))
}
