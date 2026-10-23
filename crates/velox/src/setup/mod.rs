//! The setup wizard: on a first run with no config, and on demand with `velox setup`.
//!
//! The flow is in [`wizard`], which asks through an [`Interface`]; here it is given the terminal,
//! and what it chose is written into the config file.

mod schema;
#[cfg(test)]
mod tests;
mod wizard;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use velox_core::{
    Cancel, Config, ConfigError, ConfigFile, ModelChoice, Selection, Setup, Ui, resolve_config_path,
};
use velox_protocol::{Answer, Dialog};
use velox_tui::{Prompter, Terminal};

use crate::cli::Cli;
use crate::credentials;
use crate::plugins::{self, BASE_PLUGINS, PROVIDER_PLUGINS, ProviderPlugin};
use crate::print;
use wizard::{Chosen, Interface, Stop};

impl<T: Terminal, W: Write> Interface for Prompter<T, W> {
    async fn ask(&mut self, dialog: &Dialog) -> io::Result<Option<Answer>> {
        Prompter::ask(self, dialog).await
    }

    async fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        current: Option<Selection>,
    ) -> io::Result<Option<Selection>> {
        Prompter::choose_model(self, choices, current).await
    }

    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        Prompter::serve(self, ui, cancel, work).await
    }

    fn note(&mut self, text: &str) -> io::Result<()> {
        Prompter::note(self, text)
    }
}

/// `velox setup`: runs the wizard, whatever the config says now.
pub(crate) async fn run(cli: &Cli) -> ExitCode {
    match configure_on_terminal(cli).await {
        Ok(path) => {
            print::warn(&format!("velox: wrote {}", path.display()));
            ExitCode::SUCCESS
        }
        Err(stop) => stopped(&stop),
    }
}

/// What a first run does: the wizard, when there is no config yet and a person to ask. `None`
/// when the run can go on, with the config the wizard wrote or the one that was there; `Some`
/// when the wizard did not finish, with the exit code to stop with. Without a
/// terminal there is no one to ask, and the run goes on to fail on the missing config with a
/// message that points to `velox setup`.
pub(crate) async fn first_run(cli: &Cli) -> Option<ExitCode> {
    let path = config_path(cli.config.as_deref()).ok()?;
    let missing = matches!(path.try_exists(), Ok(false));
    if !missing || !on_a_terminal() {
        return None;
    }
    print::warn("velox: no config yet, so let's set one up");
    match configure_on_terminal(cli).await {
        Ok(path) => {
            print::warn(&format!("velox: wrote {}", path.display()));
            None
        }
        Err(stop) => Some(stopped(&stop)),
    }
}

fn on_a_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn stopped(stop: &Stop) -> ExitCode {
    match stop {
        Stop::Cancelled => print::fail(
            "setup cancelled, the config was not written",
            print::EXIT_FAILURE,
        ),
        Stop::Failed(message) => print::fail(message, print::EXIT_FAILURE),
    }
}

async fn configure_on_terminal(cli: &Cli) -> Result<PathBuf, Stop> {
    if !on_a_terminal() {
        return Err(Stop::Failed(
            "setup asks questions, so it needs a terminal".to_owned(),
        ));
    }
    let path = config_path(cli.config.as_deref()).map_err(Stop::Failed)?;
    let config = current_config(&path).map_err(Stop::failed)?;
    let store = credentials::store(&config).map_err(Stop::Failed)?;
    let (setup, mut ui) = Setup::new(plugins::registry(&config), store);
    let mut prompter = Prompter::open()?;
    configure(
        &path,
        &config,
        &setup,
        &mut ui,
        &mut prompter,
        &PROVIDER_PLUGINS,
    )
    .await?;
    Ok(path)
}

fn config_path(flag: Option<&Path>) -> Result<PathBuf, String> {
    resolve_config_path(
        flag.map(Path::to_owned),
        std::env::var_os("VELOX_CONFIG").map(Into::into),
        std::env::home_dir(),
    )
    .ok_or_else(|| "no config file: set HOME, VELOX_CONFIG or --config".to_owned())
}

/// The config the wizard starts from: what the file says, or nothing yet when there is no file.
fn current_config(path: &Path) -> Result<Config, ConfigError> {
    match Config::load(path) {
        Err(ConfigError::NotFound { .. }) => Ok(Config::default()),
        loaded => loaded,
    }
}

/// Asks the user what to set up, starting from `config`, which is what the file at `path` says
/// now, and writes the answers into the file. Nothing is written if the user gives up.
async fn configure(
    path: &Path,
    config: &Config,
    setup: &Setup,
    ui: &mut Ui,
    interface: &mut impl Interface,
    offered: &[ProviderPlugin],
) -> Result<(), Stop> {
    let chosen = wizard::choose(setup, ui, interface, config, offered).await?;
    let mut file = ConfigFile::open(path).map_err(Stop::failed)?;
    apply(&mut file, &chosen);
    file.save().map_err(Stop::failed)
}

/// What the wizard owns of the config: the base plugins and the provider's entry, and the default
/// model and level. The rest of the file is the user's.
fn apply(file: &mut ConfigFile, chosen: &Chosen) {
    for base in BASE_PLUGINS {
        file.ensure_plugin(base);
    }
    file.enable_plugin(chosen.plugin);
    if let Some(section) = &chosen.config {
        file.set_plugin_config(chosen.plugin, section);
    }
    file.set_default_model(&chosen.selection.model, chosen.selection.level);
}
