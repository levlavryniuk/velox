//! The TOML config file: strict, with file and line in every error.

use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;
use velox_protocol::ThinkingLevel;

use crate::retry::RetryPolicy;

/// velox's global directory, relative to the home directory.
pub(crate) const GLOBAL_DIR: &str = ".config/velox";

/// The parsed config file.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The default active model.
    pub model: Option<ModelRef>,
    /// The thinking level the default model runs at, which a model that does not support it
    /// clamps to the nearest it does. A resumed session keeps the level it last used.
    pub thinking: Option<ThinkingLevel>,
    /// Where velox keeps its data, sessions included; see [`Config::sessions_dir`].
    pub data_dir: Option<PathBuf>,
    /// Where sessions are stored; overrides the `sessions` folder of the data directory.
    pub sessions_dir: Option<PathBuf>,
    /// How failed provider requests are retried.
    pub retry: RetryPolicy,
    /// How long a hook gets to answer unless its plugin's entry says otherwise.
    pub hook_timeout: Duration,
    /// The plugin entries, in file order. File order is config order.
    pub plugins: Vec<PluginEntry>,
}

/// How long a hook gets to answer when neither `[hooks] timeout` nor the plugin's `hook_timeout`
/// says.
const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(10);

impl Default for Config {
    /// The config of a file that says nothing: no model and no plugins.
    fn default() -> Self {
        Self {
            model: None,
            thinking: None,
            data_dir: None,
            sessions_dir: None,
            retry: RetryPolicy::default(),
            hook_timeout: DEFAULT_HOOK_TIMEOUT,
            plugins: Vec::new(),
        }
    }
}

/// One `[[plugin]]` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    /// The plugin id; must equal the id the plugin reports at the handshake.
    pub id: String,
    /// Whether the plugin loads. A disabled entry keeps its place and config.
    pub enabled: bool,
    /// Where a third-party plugin was installed from; `None` for a first-party plugin.
    pub source: Option<PluginSource>,
    /// How long this plugin's hooks get to answer; `None` leaves it to `[hooks] timeout`.
    pub hook_timeout: Option<Duration>,
    /// The `[plugin.config]` section as JSON; an empty object when absent.
    pub config: serde_json::Value,
}

/// The `source` of a third-party `[[plugin]]` entry: a cargo dependency spec naming what
/// `velox plugin add` installed, which lives in `<data dir>/plugins/<id>/`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawSource")]
pub struct PluginSource {
    /// The crates.io package.
    pub crate_name: Option<String>,
    /// The version requirement for `crate_name`.
    pub version: Option<String>,
    /// The git repository.
    pub git: Option<String>,
    /// The git revision.
    pub rev: Option<String>,
    /// The git tag.
    pub tag: Option<String>,
    /// The git branch.
    pub branch: Option<String>,
    /// A local path.
    pub path: Option<PathBuf>,
    /// The installed executable: `bin` as written, else the crate name.
    pub bin: String,
}

impl PluginSource {
    /// Where the executable of the plugin `id` is, when third-party plugins are installed in
    /// `plugins_dir`: `<plugins_dir>/<id>/bin/<bin>`, which is where `cargo install --root`
    /// puts it.
    #[must_use]
    pub fn program_in(&self, plugins_dir: &Path, id: &str) -> PathBuf {
        plugins_dir.join(id).join("bin").join(&self.bin)
    }
}

/// A [`PluginSource`] as written in the file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSource {
    #[serde(rename = "crate")]
    crate_name: Option<String>,
    version: Option<String>,
    git: Option<String>,
    rev: Option<String>,
    tag: Option<String>,
    branch: Option<String>,
    path: Option<PathBuf>,
    bin: Option<String>,
}

impl TryFrom<RawSource> for PluginSource {
    type Error = String;

    fn try_from(raw: RawSource) -> Result<Self, Self::Error> {
        let bin = raw
            .bin
            .or_else(|| raw.crate_name.clone())
            .ok_or("`source` needs `crate` or `bin` to name the installed executable")?;
        Ok(Self {
            crate_name: raw.crate_name,
            version: raw.version,
            git: raw.git,
            rev: raw.rev,
            tag: raw.tag,
            branch: raw.branch,
            path: raw.path,
            bin,
        })
    }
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

/// What a request is made with: a model and the thinking level it runs at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The model.
    pub model: ModelRef,
    /// How much it reasons.
    pub level: ThinkingLevel,
}

/// Why the config could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// There is no file at the path.
    #[error("no config found at {}: run `velox setup`, or see the README for an example", .path.display())]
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
    thinking: Option<ThinkingLevel>,
    data_dir: Option<PathBuf>,
    sessions_dir: Option<PathBuf>,
    #[serde(default)]
    retry: RawRetry,
    #[serde(default)]
    hooks: RawHooks,
    #[serde(default)]
    plugin: Vec<RawPlugin>,
}

/// The `[hooks]` section.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHooks {
    timeout: Option<HumanDuration>,
}

/// The `[retry]` section; what it leaves out keeps the [`RetryPolicy`] default.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRetry {
    attempts: Option<NonZeroU32>,
    base_delay: Option<HumanDuration>,
    max_delay: Option<HumanDuration>,
}

impl RawRetry {
    fn into_policy(self) -> RetryPolicy {
        let default = RetryPolicy::default();
        RetryPolicy {
            attempts: self.attempts.unwrap_or(default.attempts),
            base_delay: self.base_delay.map_or(default.base_delay, |delay| delay.0),
            max_delay: self.max_delay.map_or(default.max_delay, |delay| delay.0),
        }
    }
}

/// A duration written as text, such as `"500ms"` or `"2s"`.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct HumanDuration(Duration);

impl TryFrom<String> for HumanDuration {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        humantime::parse_duration(&value)
            .map(Self)
            .map_err(|error| format!("invalid duration `{value}`: {error}"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlugin {
    id: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    source: Option<PluginSource>,
    hook_timeout: Option<HumanDuration>,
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
                    source: plugin.source,
                    hook_timeout: plugin.hook_timeout.map(|timeout| timeout.0),
                    config,
                })
            })
            .collect::<Result<_, ConfigError>>()?;
        Ok(Self {
            model: raw.model,
            thinking: raw.thinking,
            data_dir: raw.data_dir,
            sessions_dir: raw.sessions_dir,
            retry: raw.retry.into_policy(),
            hook_timeout: raw
                .hooks
                .timeout
                .map_or(DEFAULT_HOOK_TIMEOUT, |timeout| timeout.0),
            plugins,
        })
    }

    /// Where sessions live: `sessions_dir` from the file, else `sessions` inside the data
    /// directory. See [`data_dir`](Self::data_dir).
    ///
    /// Returns `None` only when nothing is configured and there is no home directory.
    #[must_use]
    pub fn sessions_dir(&self, host: &HostDirs) -> Option<PathBuf> {
        self.sessions_dir
            .clone()
            .or_else(|| Some(self.data_dir(host)?.join("sessions")))
    }

    /// Where third-party plugins are installed: `plugins` inside the data directory.
    #[must_use]
    pub fn plugins_dir(&self, host: &HostDirs) -> Option<PathBuf> {
        Some(self.data_dir(host)?.join("plugins"))
    }

    /// The credential store: `credentials.json` inside the data directory.
    #[must_use]
    pub fn credentials_path(&self, host: &HostDirs) -> Option<PathBuf> {
        Some(self.data_dir(host)?.join("credentials.json"))
    }

    /// The data directory: `VELOX_DATA_DIR`, then `data_dir` from the file, then the platform
    /// default (`$XDG_DATA_HOME/velox`, `~/.local/share/velox`, or
    /// `~/Library/Application Support/velox` on macOS).
    ///
    /// Returns `None` only when nothing is configured and there is no home directory.
    #[must_use]
    pub fn data_dir(&self, host: &HostDirs) -> Option<PathBuf> {
        host.velox_data_dir
            .clone()
            .or_else(|| self.data_dir.clone())
            .or_else(|| host.default_data_dir())
    }
}

/// The directories the host environment points at, which locate velox's data.
#[derive(Debug, Clone, Default)]
pub struct HostDirs {
    /// `VELOX_DATA_DIR`.
    pub velox_data_dir: Option<PathBuf>,
    /// `XDG_DATA_HOME`.
    pub xdg_data_home: Option<PathBuf>,
    /// The user's home directory.
    pub home: Option<PathBuf>,
}

impl HostDirs {
    /// What the process's environment says.
    #[must_use]
    pub fn from_process() -> Self {
        let path_var = |name| std::env::var_os(name).map(PathBuf::from);
        Self {
            velox_data_dir: path_var("VELOX_DATA_DIR"),
            xdg_data_home: path_var("XDG_DATA_HOME"),
            home: std::env::home_dir(),
        }
    }

    fn default_data_dir(&self) -> Option<PathBuf> {
        if cfg!(target_os = "macos") {
            let home = self.home.as_ref()?;
            return Some(home.join("Library/Application Support/velox"));
        }
        let data_home = match (&self.xdg_data_home, &self.home) {
            (Some(xdg), _) if xdg.is_absolute() => xdg.clone(),
            (_, Some(home)) => home.join(".local/share"),
            (_, None) => return None,
        };
        Some(data_home.join("velox"))
    }
}

pub(crate) fn line_and_column(source: &str, offset: usize) -> (usize, usize) {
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
        .or_else(|| home.map(|home| home.join(GLOBAL_DIR).join("config.toml")))
}
