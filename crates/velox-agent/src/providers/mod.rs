//! The commands that look at the providers of the config without starting a run: log in and out,
//! list the models, check the setup and complete the command line.
//!
//! They meet the plugins the way the setup wizard does, through a [`Setup`] host, since a run's
//! [`Core`](velox_engine::Core) needs a model and a credential that these commands exist to help
//! you get.

mod completions;
mod doctor;
mod login;
mod models;

use std::fmt::Display;
use std::path::PathBuf;
use std::process::ExitCode;

use velox_engine::{
    Config, CredentialStore, PluginEntry, ProviderLogin, Setup, SetupPlugin, StartError, Ui,
};
use velox_terminal_ui::DIALOG_KINDS;

use crate::ask::Stop;
use crate::cli::Cli;
use crate::{config, credentials, plugins, print};

pub(crate) use completions::completions;
pub(crate) use doctor::doctor;
pub(crate) use login::{log_in, log_out};
pub(crate) use models::models;

/// Why a command stopped, and the exit code that says so.
pub(crate) struct Exit {
    message: String,
    code: u8,
}

impl Exit {
    /// The command line, the config or the credentials are wrong: nothing was tried.
    pub(crate) fn usage(message: impl Display) -> Self {
        Self {
            message: message.to_string(),
            code: print::EXIT_USAGE,
        }
    }

    /// What was tried did not work.
    pub(crate) fn failure(message: impl Display) -> Self {
        Self {
            message: message.to_string(),
            code: print::EXIT_FAILURE,
        }
    }

    /// Reports the reason on stderr and returns the code to exit with.
    pub(crate) fn report(self) -> ExitCode {
        print::fail(&self.message, self.code)
    }
}

impl From<Stop> for Exit {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::failure("cancelled, nothing was changed"),
            Stop::Failed(message) => Self::failure(message),
        }
    }
}

/// How a command ended, as the exit code of the process.
pub(crate) fn finish(done: Result<(), Exit>) -> ExitCode {
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(exit) => exit.report(),
    }
}

/// An enabled `[[plugin]]` entry, and the plugin it loaded or why it did not.
pub(crate) struct Meeting {
    pub(crate) entry: PluginEntry,
    pub(crate) plugin: Result<SetupPlugin, StartError>,
}

/// A provider that declares a way to log in, with the plugin that has it.
pub(crate) struct Account {
    /// The plugin, whole: `only` narrows it to the provider.
    pub(crate) plugin: SetupPlugin,
    pub(crate) login: ProviderLogin,
}

impl Account {
    /// The plugin with only this account's provider.
    pub(crate) fn provider_plugin(&self) -> SetupPlugin {
        self.plugin.clone().only(&self.login.provider)
    }
}

/// The config and the plugins it enables, loaded for a command that is not a run.
pub(crate) struct Loaded {
    pub(crate) path: PathBuf,
    pub(crate) config: Config,
    pub(crate) store: CredentialStore,
    pub(crate) setup: Setup,
    /// What the plugins show and ask the user while a login runs.
    pub(crate) ui: Ui,
    pub(crate) plugins: Vec<Meeting>,
}

impl Loaded {
    /// The config `--config`, `VELOX_CONFIG` or the home default names, and its plugins.
    pub(crate) async fn open(cli: &Cli) -> Result<Self, Exit> {
        let path = config::path(cli.config.as_deref()).map_err(Exit::usage)?;
        let config = Config::load(&path).map_err(Exit::usage)?;
        Self::load(path, config).await
    }

    /// The plugins `config`, which is at `path`, enables. One that does not load is kept with
    /// the reason.
    pub(crate) async fn load(path: PathBuf, config: Config) -> Result<Self, Exit> {
        let store = credentials::store(&config).map_err(Exit::usage)?;
        let (setup, ui) = Setup::new(plugins::registry(&config), store.clone(), &DIALOG_KINDS);
        let mut plugins = Vec::new();
        for entry in config.plugins.iter().filter(|entry| entry.enabled) {
            plugins.push(Meeting {
                entry: entry.clone(),
                plugin: setup.load_entry(entry).await,
            });
        }
        Ok(Self {
            path,
            config,
            store,
            setup,
            ui,
            plugins,
        })
    }

    /// The loaded plugins.
    pub(crate) fn loaded(&self) -> impl Iterator<Item = (&PluginEntry, &SetupPlugin)> {
        self.plugins
            .iter()
            .filter_map(|meeting| Some((&meeting.entry, meeting.plugin.as_ref().ok()?)))
    }

    /// The providers that declare a way to log in, in config order.
    pub(crate) fn accounts(&self) -> Result<Vec<Account>, Exit> {
        let mut accounts = Vec::new();
        for (_, plugin) in self.loaded() {
            let logins = self.setup.logins(plugin).map_err(Exit::usage)?;
            accounts.extend(logins.into_iter().map(|login| Account {
                plugin: plugin.clone(),
                login,
            }));
        }
        Ok(accounts)
    }
}
