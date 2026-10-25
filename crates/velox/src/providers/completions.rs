//! `velox completions`: a completion script that knows this config's plugins, providers and
//! models.

use std::process::ExitCode;

use clap::builder::PossibleValuesParser;
use clap::{Arg, Command, CommandFactory};
use clap_complete::Shell;

use super::{Exit, Loaded, models};
use crate::cli::Cli;
use crate::plugins::PRESETS;
use crate::print;

/// Prints the completion script of `shell`. When the config cannot be loaded the script still
/// completes the command line, without the values the config would give.
pub(crate) async fn completions(cli: &Cli, shell: Shell) -> ExitCode {
    let mut command = Cli::command();
    let loaded = Loaded::open(cli).await;
    match loaded {
        Ok(loaded) => match known_values(&loaded).await {
            Ok(values) => command = values.into_command(command),
            Err(exit) => skip_config(&exit),
        },
        Err(exit) => skip_config(&exit),
    }
    clap_complete::generate(shell, &mut command, "velox", &mut std::io::stdout());
    ExitCode::SUCCESS
}

fn skip_config(exit: &Exit) {
    print::warn(&format!(
        "velox: completing without the config: {}",
        exit.message
    ));
}

/// What the config knows that completion can offer.
struct Values {
    plugins: Vec<String>,
    providers: Vec<String>,
    models: Vec<String>,
}

async fn known_values(loaded: &Loaded) -> Result<Values, Exit> {
    let mut providers: Vec<String> = loaded
        .accounts()?
        .into_iter()
        .map(|account| account.login.provider)
        .collect();
    providers.extend(
        PRESETS
            .iter()
            .filter_map(|preset| preset.name())
            .map(str::to_owned),
    );
    providers.sort();
    providers.dedup();
    let listing = models::list(loaded, None).await?;
    Ok(Values {
        plugins: loaded
            .config
            .plugins
            .iter()
            .map(|entry| entry.id.clone())
            .collect(),
        providers,
        models: listing
            .choices
            .iter()
            .map(|choice| choice.reference.to_string())
            .collect(),
    })
}

impl Values {
    /// `command` with these values as the possible values of the arguments they complete.
    fn into_command(self, command: Command) -> Command {
        let plugin_ids = |arg: Arg| offer(arg, &self.plugins);
        let provider_ids = |arg: Arg| offer(arg, &self.providers);
        command
            .mut_arg("model", |arg| offer(arg, &self.models))
            .mut_subcommand("plugin", |plugin| {
                plugin
                    .mut_subcommand("update", |update| update.mut_arg("name", plugin_ids))
                    .mut_subcommand("remove", |remove| remove.mut_arg("name", plugin_ids))
            })
            .mut_subcommand("login", |login| login.mut_arg("provider", provider_ids))
            .mut_subcommand("logout", |logout| logout.mut_arg("provider", provider_ids))
            .mut_subcommand("models", |models| models.mut_arg("provider", provider_ids))
    }
}

/// `arg`, completing to `values` when there are any.
fn offer(arg: Arg, values: &[String]) -> Arg {
    if values.is_empty() {
        arg
    } else {
        arg.value_parser(PossibleValuesParser::new(values.to_vec()))
    }
}
