//! `velox plugin`: installing, updating, removing and listing third-party plugins.
//!
//! A plugin is a Rust crate that `cargo install` builds into a root of its own, under the data
//! directory (see [`installs`]). The config entry that names it holds the `source` it was
//! installed from, which is what `update` builds again.

mod add;
mod cargo;
mod installs;
mod list;
mod remove;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;

use velox_core::{Config, ConfigFile, HostDirs, PluginEntry, Registry, Setup, Ui};

use crate::ask::Stop;
use crate::cli::{Cli, PluginCommand};
use crate::{config, credentials, print};
use installs::Installs;

/// `velox plugin ...`.
pub(crate) async fn run(cli: &Cli, command: &PluginCommand) -> ExitCode {
    let done = match Context::open(cli) {
        Ok(cx) => dispatch(&cx, command).await,
        Err(stop) => Err(stop),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Cancelled) => print::fail("cancelled, nothing was changed", print::EXIT_FAILURE),
        Err(Stop::Failed(message)) => print::fail(&message, print::EXIT_FAILURE),
    }
}

async fn dispatch(cx: &Context, command: &PluginCommand) -> Result<(), Stop> {
    match command {
        PluginCommand::Add(args) => add::add(cx, args).await,
        PluginCommand::Update { name } => update::update(cx, name.as_deref()).await,
        PluginCommand::Remove { name } => remove::remove(cx, name),
        PluginCommand::List => {
            list::list(cx);
            Ok(())
        }
    }
}

/// The config a `velox plugin` command reads and edits, and where the plugins are.
struct Context {
    config_path: PathBuf,
    config: Config,
    installs: Installs,
}

impl Context {
    /// Plugins are managed in a config that exists: without one, `velox setup` has not run, and
    /// a config holding only this plugin would keep it from running.
    fn open(cli: &Cli) -> Result<Self, Stop> {
        let config_path = config::path(cli.config.as_deref()).map_err(Stop::Failed)?;
        let config = Config::load(&config_path).map_err(Stop::failed)?;
        let dir = config.plugins_dir(&HostDirs::from_process()).ok_or_else(|| {
            Stop::failed(
                "no data directory to install plugins in: set HOME, VELOX_DATA_DIR or `data_dir` \
                 in the config",
            )
        })?;
        Ok(Self {
            config_path,
            config,
            installs: Installs::new(dir),
        })
    }

    fn entry(&self, id: &str) -> Option<&PluginEntry> {
        self.config.plugins.iter().find(|entry| entry.id == id)
    }

    /// The config file, to change and save.
    fn config_file(&self) -> Result<ConfigFile, Stop> {
        ConfigFile::open(&self.config_path).map_err(Stop::failed)
    }

    /// A host for meeting a plugin that is not loaded yet.
    fn setup(&self) -> Result<(Setup, Ui), Stop> {
        let store = credentials::store(&self.config).map_err(Stop::Failed)?;
        Ok(Setup::new(Registry::new(), store))
    }
}
