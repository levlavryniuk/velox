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
pub const GLOBAL_DIR: &str = ".config/velox";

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
    /// The favourite models, in the order they were marked, which is the order cycling visits
    /// them in.
    pub favourites: Vec<Favourite>,
    /// The plugin entries, in file order. File order is config order.
    pub plugins: Vec<PluginEntry>,
    /// What is wrong with the file without stopping it from loading.
    pub warnings: Vec<String>,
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
            favourites: Vec::new(),
            plugins: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// One `[[favourite]]` entry: a model the user marked for cycling.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Favourite {
    /// The model, which the catalog need not offer right now: a provider that is off for a while
    /// does not lose the user's favourites.
    pub model: ModelRef,
    /// The thinking level the user last asked of this model, as they asked it: choosing the model
    /// asks for it again, and the model runs at the nearest level it supports then. `None` until
    /// they have asked.
    #[serde(default)]
    pub thinking: Option<ThinkingLevel>,
}

/// One `[[plugin]]` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    /// The plugin id; must equal the id the plugin reports at the handshake.
    pub id: String,
    /// Whether the plugin loads. A disabled entry keeps its place and config.
    pub enabled: bool,
    /// Where a third-party plugin comes from; `None` for a first-party plugin.
    pub source: Option<PluginSource>,
    /// How long this plugin's hooks get to answer; `None` leaves it to `[hooks] timeout`.
    pub hook_timeout: Option<Duration>,
    /// The `[plugin.config]` section as JSON; an empty object when absent.
    pub config: serde_json::Value,
}

/// The `source` of a third-party `[[plugin]]` entry: where its executable comes from.
///
/// An installed plugin is a copy that `vx plugin add` built with cargo. A *linked* plugin
/// ([`Path`](Self::Path) and [`Command`](Self::Command)) is run from where it lives, so a
/// reload picks up what changed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawSource")]
pub enum PluginSource {
    /// A crate that `cargo install` put in `<data dir>/plugins/<id>/`.
    Cargo(CargoSource),
    /// A crate on disk that velox builds in place, and runs, on every start and reload.
    Path {
        /// The crate's directory.
        path: PathBuf,
        /// The executable that is the plugin, when the crate has several.
        bin: Option<String>,
    },
    /// Any executable that speaks the protocol, started as written.
    Command {
        /// What is run.
        program: String,
        /// What it is given.
        args: Vec<String>,
    },
}

impl PluginSource {
    /// Whether the plugin runs from where its source lives, instead of from a copy that was
    /// installed.
    #[must_use]
    pub fn is_linked(&self) -> bool {
        match self {
            Self::Cargo(_) => false,
            Self::Path { .. } | Self::Command { .. } => true,
        }
    }
}

/// What a plugin was installed from with `cargo install`: a cargo dependency spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoSource {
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
    /// The installed executable: `bin` as written, else the crate name.
    pub bin: String,
}

impl CargoSource {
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
    command: Option<Vec<String>>,
    bin: Option<String>,
}

impl RawSource {
    /// The keys that say what to `cargo install`.
    fn cargo_keys(&self) -> Vec<&'static str> {
        let keys = [
            ("crate", self.crate_name.is_some()),
            ("version", self.version.is_some()),
            ("git", self.git.is_some()),
            ("rev", self.rev.is_some()),
            ("tag", self.tag.is_some()),
            ("branch", self.branch.is_some()),
        ];
        keys.into_iter()
            .filter_map(|(key, present)| present.then_some(key))
            .collect()
    }
}

impl TryFrom<RawSource> for PluginSource {
    type Error = String;

    fn try_from(raw: RawSource) -> Result<Self, Self::Error> {
        let cargo_keys = raw.cargo_keys();
        match (raw.path, raw.command) {
            (Some(_), Some(_)) => Err("`source` takes `path` or `command`, not both".to_owned()),
            (Some(path), None) => linked_path(path, raw.bin, &cargo_keys),
            (None, Some(command)) => linked_command(command, raw.bin.is_some(), &cargo_keys),
            (None, None) => {
                let bin = raw
                    .bin
                    .or_else(|| raw.crate_name.clone())
                    .ok_or("`source` needs `crate` or `bin` to name the installed executable")?;
                Ok(Self::Cargo(CargoSource {
                    crate_name: raw.crate_name,
                    version: raw.version,
                    git: raw.git,
                    rev: raw.rev,
                    tag: raw.tag,
                    branch: raw.branch,
                    bin,
                }))
            }
        }
    }
}

fn linked_path(
    path: PathBuf,
    bin: Option<String>,
    cargo_keys: &[&str],
) -> Result<PluginSource, String> {
    if let Some(key) = cargo_keys.first() {
        return Err(format!("`source` with a `path` cannot have `{key}`"));
    }
    if !path.is_absolute() {
        return Err(format!(
            "`path` must be an absolute path, and `{}` is not",
            path.display()
        ));
    }
    Ok(PluginSource::Path { path, bin })
}

fn linked_command(
    command: Vec<String>,
    has_bin: bool,
    cargo_keys: &[&str],
) -> Result<PluginSource, String> {
    if let Some(key) = cargo_keys.first().copied().or(has_bin.then_some("bin")) {
        return Err(format!("`source` with a `command` cannot have `{key}`"));
    }
    let mut words = command.into_iter();
    let program = words
        .next()
        .ok_or("`command` must name the program to run")?;
    Ok(PluginSource::Command {
        program,
        args: words.collect(),
    })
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
    #[error(
        "no config found at {}: run `vx setup` to make one, or see `vx docs config` for what it holds",
        .path.display()
    )]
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
    /// The file could not be written.
    #[error("cannot write {}: {source}", .path.display())]
    Write {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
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
    favourite: Vec<Favourite>,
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

    /// Validates `source` as the content of the config file at `path`, which is only named for
    /// the errors. This is [`load`](Self::load) for a config that is not written yet.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when `source` is malformed or has unknown keys.
    pub fn parse(source: &str, path: &Path) -> Result<Self, ConfigError> {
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
        let (favourites, repeated) = first_of_each(raw.favourite);
        let warnings = repeated
            .into_iter()
            .map(|model| {
                format!(
                    "{}: favourite `{model}` is listed twice; the first entry counts",
                    path.display()
                )
            })
            .collect();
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
            favourites,
            plugins,
            warnings,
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

/// The first entry for each model of `favourites`, and the model of every entry after it.
fn first_of_each(favourites: Vec<Favourite>) -> (Vec<Favourite>, Vec<ModelRef>) {
    let mut kept: Vec<Favourite> = Vec::new();
    let mut repeated = Vec::new();
    for favourite in favourites {
        if kept.iter().any(|earlier| earlier.model == favourite.model) {
            repeated.push(favourite.model);
        } else {
            kept.push(favourite);
        }
    }
    (kept, repeated)
}

/// The directories the host environment points at, which locate velox's data.
#[derive(Debug, Clone, Default)]
pub struct HostDirs {
    /// `VELOX_DATA_DIR`.
    pub velox_data_dir: Option<PathBuf>,
    /// `XDG_DATA_HOME`.
    pub xdg_data_home: Option<PathBuf>,
    /// `VELOX_CACHE_DIR`.
    pub velox_cache_dir: Option<PathBuf>,
    /// `XDG_CACHE_HOME`.
    pub xdg_cache_home: Option<PathBuf>,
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
            velox_cache_dir: path_var("VELOX_CACHE_DIR"),
            xdg_cache_home: path_var("XDG_CACHE_HOME"),
            home: std::env::home_dir(),
        }
    }

    /// Where velox keeps what it can fetch again: `VELOX_CACHE_DIR`, then
    /// `$XDG_CACHE_HOME/velox`, then `~/.cache/velox`.
    ///
    /// Returns `None` only when nothing is configured and there is no home directory.
    #[must_use]
    pub fn cache_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.velox_cache_dir {
            return Some(dir.clone());
        }
        let cache_home = match (&self.xdg_cache_home, &self.home) {
            (Some(xdg), _) if xdg.is_absolute() => xdg.clone(),
            (_, Some(home)) => home.join(".cache"),
            (_, None) => return None,
        };
        Some(cache_home.join("velox"))
    }

    /// Where `vx plugin new` puts the source of a plugin unless told otherwise:
    /// `~/.config/velox/plugins`, so that what is written for velox is in one place.
    #[must_use]
    pub fn plugin_sources_dir(&self) -> Option<PathBuf> {
        Some(self.home.as_ref()?.join(GLOBAL_DIR).join("plugins"))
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

/// The 1-based line and column of the byte `offset` in `source`, for errors that name them.
#[must_use]
pub fn line_and_column(source: &str, offset: usize) -> (usize, usize) {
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
