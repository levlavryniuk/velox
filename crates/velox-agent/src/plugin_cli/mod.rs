//! `vx plugin`: installing, linking, updating, removing, turning on or off, and listing plugins.
//!
//! An installed plugin is a Rust crate that `cargo install` builds into a root of its own, under
//! the data directory (see [`installs`]). The config entry that names it holds the `source` it
//! was installed from, which is what `update` builds again.
//!
//! A linked plugin is not copied: velox runs it from where its source lives (see [`link`]).

mod add;
pub(crate) mod installs;
mod link;
pub(crate) mod list;
mod new;
mod remove;
mod template;
mod toggle;
mod update;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use velox_engine::{Config, ConfigFile, HostDirs, Linker, PluginEntry, Registry, Setup, Ui};
use velox_terminal_ui::{DIALOG_KINDS, Keymap};

use crate::ask::Stop;
use crate::cli::{Cli, PluginCommand};
use crate::{config, credentials, print};
use installs::Installs;

/// `vx plugin ...`.
pub(crate) async fn run(cli: &Cli, command: &PluginCommand, keymap: Keymap) -> ExitCode {
    let done = if let PluginCommand::New { name, dir } = command {
        new_plugin(cli, keymap, name, dir.as_deref()).await
    } else {
        match Context::open(cli, keymap) {
            Ok(cx) => dispatch(&cx, command).await,
            Err(stop) => Err(stop),
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Cancelled) => print::fail("cancelled, nothing was changed", print::EXIT_FAILURE),
        Err(Stop::Failed(message)) => print::fail(&message, print::EXIT_FAILURE),
    }
}

/// `vx plugin new` works without a config, since writing a crate needs none: it only skips the
/// link.
async fn new_plugin(cli: &Cli, keymap: Keymap, name: &str, dir: Option<&Path>) -> Result<(), Stop> {
    let config_path = config::path(cli.config.as_deref()).map_err(Stop::Failed)?;
    if config_path.exists() {
        new::new(&Context::open(cli, keymap)?, name, dir).await
    } else {
        new::new_unlinked(name, dir)
    }
}

async fn dispatch(cx: &Context, command: &PluginCommand) -> Result<(), Stop> {
    match command {
        PluginCommand::Add(args) => add::add(cx, args).await,
        PluginCommand::Update { name } => update::update(cx, name.as_deref()).await,
        PluginCommand::Remove { name } => remove::remove(cx, name),
        PluginCommand::New { name, dir } => new::new(cx, name, dir.as_deref()).await,
        PluginCommand::Enable { name } => toggle::enable(cx, name),
        PluginCommand::Disable { name } => toggle::disable(cx, name),
        PluginCommand::List => {
            list::list(cx);
            Ok(())
        }
    }
}

/// The config a `vx plugin` command reads and edits, and where the plugins are.
struct Context {
    config_path: PathBuf,
    config: Config,
    installs: Installs,
    /// Builds the linked plugins.
    linker: Linker,
    /// Where `plugin new` writes a plugin unless told otherwise.
    sources_dir: Option<PathBuf>,
    /// The keys of the questions a command asks at the terminal.
    keymap: Keymap,
}

impl Context {
    /// Plugins are managed in a config that exists: without one, `vx setup` has not run, and
    /// a config holding only this plugin would keep it from running.
    fn open(cli: &Cli, keymap: Keymap) -> Result<Self, Stop> {
        let config_path = config::path(cli.config.as_deref()).map_err(Stop::Failed)?;
        let config = Config::load(&config_path).map_err(Stop::failed)?;
        let host = HostDirs::from_process();
        let dir = config.plugins_dir(&host).ok_or_else(|| {
            Stop::failed(
                "no data directory to install plugins in: set HOME, VELOX_DATA_DIR or `data_dir` \
                 in the config",
            )
        })?;
        Ok(Self {
            config_path,
            config,
            linker: Linker::in_plugins_dir(&dir),
            installs: Installs::new(dir),
            sources_dir: host.plugin_sources_dir(),
            keymap,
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
        Ok(Setup::new(Registry::new(), store, &DIALOG_KINDS))
    }
}
