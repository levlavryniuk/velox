//! The setup wizard: on a first run with no config, and on demand with `vx setup`.
//!
//! The flow is in [`wizard`], which asks through an [`Interface`]; here it is given the terminal,
//! and what it chose is written into the config file (and the theme into the theme file).

#[cfg(test)]
mod tests;
pub(crate) mod wizard;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use velox_engine::{Config, ConfigError, ConfigFile, Preset, Setup, Ui};
use velox_terminal_ui::{DIALOG_KINDS, Keymap, Prompter};

use crate::ask::{Interface, Stop, on_a_terminal};
use crate::cli::Cli;
use crate::config;
use crate::credentials;
use crate::plugins::{self, BASE_PLUGINS, EXTRAS, PRESETS};
use crate::print;
use crate::theme;
use wizard::Chosen;

/// `vx setup`: runs the wizard, whatever the config says now.
pub(crate) async fn run(cli: &Cli, keymap: Keymap) -> ExitCode {
    match configure_on_terminal(cli, keymap).await {
        Ok(path) => {
            print::warn(&format!("vx: wrote {}", path.display()));
            ExitCode::SUCCESS
        }
        Err(stop) => stopped(&stop),
    }
}

/// What a first run does: the wizard, when there is no config yet and a person to ask. `None`
/// when the run can go on, with the config the wizard wrote or the one that was there; `Some`
/// when the wizard did not finish, with the exit code to stop with. Without a
/// terminal there is no one to ask, and the run goes on to fail on the missing config with a
/// message that points to `vx setup`. The keys of the wizard's questions come from
/// `load_keymap`, which is only called when the wizard runs.
pub(crate) async fn first_run(
    cli: &Cli,
    load_keymap: impl FnOnce() -> Result<Keymap, String>,
) -> Option<ExitCode> {
    let path = config::path(cli.config.as_deref()).ok()?;
    let missing = matches!(path.try_exists(), Ok(false));
    if !missing || !on_a_terminal() {
        return None;
    }
    let keymap = match load_keymap() {
        Ok(keymap) => keymap,
        Err(message) => return Some(print::fail(&message, print::EXIT_USAGE)),
    };
    print::warn("vx: no config yet, so let's set one up");
    match configure_on_terminal(cli, keymap).await {
        Ok(path) => {
            print::warn(&format!("vx: wrote {}", path.display()));
            None
        }
        Err(stop) => Some(stopped(&stop)),
    }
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

async fn configure_on_terminal(cli: &Cli, keymap: Keymap) -> Result<PathBuf, Stop> {
    if !on_a_terminal() {
        return Err(Stop::Failed(
            "setup asks questions, so it needs a terminal".to_owned(),
        ));
    }
    let path = config::path(cli.config.as_deref()).map_err(Stop::Failed)?;
    let config = current_config(&path).map_err(Stop::failed)?;
    let store = credentials::store(&config).map_err(Stop::Failed)?;
    let (setup, mut ui) = Setup::new(plugins::registry(&config), store, &DIALOG_KINDS);
    let mut prompter = Prompter::open(keymap)?;
    let theme_file = theme::file();
    configure(
        &path,
        &config,
        &setup,
        &mut ui,
        &mut prompter,
        &PRESETS,
        theme_file.as_deref(),
    )
    .await?;
    Ok(path)
}

/// The config the wizard starts from: what the file says, or nothing yet when there is no file.
fn current_config(path: &Path) -> Result<Config, ConfigError> {
    match Config::load(path) {
        Err(ConfigError::NotFound { .. }) => Ok(Config::default()),
        loaded => loaded,
    }
}

/// Asks the user what to set up, starting from `config`, which is what the file at `path` says
/// now, and writes the answers into the file. Nothing is written if the user gives up. The last
/// question is the theme, which is saved in the theme file at `theme`, when there is one, as soon
/// as it is chosen.
async fn configure(
    path: &Path,
    config: &Config,
    setup: &Setup,
    ui: &mut Ui,
    interface: &mut impl Interface,
    offered: &[Preset],
    theme: Option<&Path>,
) -> Result<(), Stop> {
    let chosen = wizard::choose(setup, ui, interface, config, offered, theme).await?;
    let mut file = ConfigFile::open(path).map_err(Stop::failed)?;
    apply(&mut file, &chosen);
    file.save().map_err(Stop::failed)
}

/// What the wizard owns of the config: the base plugins and the provider's entry, and the default
/// model and level, and the Extras, each with an entry that is enabled or not. The rest of the
/// file is the user's.
fn apply(file: &mut ConfigFile, chosen: &Chosen) {
    for base in BASE_PLUGINS {
        file.ensure_plugin(base);
    }
    for extra in &EXTRAS {
        file.ensure_plugin(extra.id);
        if chosen.extras.contains(&extra.id) {
            file.enable_plugin(extra.id);
        } else {
            file.disable_plugin(extra.id);
        }
    }
    file.enable_plugin(chosen.plugin);
    if let Some(section) = &chosen.config {
        file.set_plugin_config(chosen.plugin, section);
    }
    file.set_default_model(&chosen.selection.model, chosen.selection.level);
}
