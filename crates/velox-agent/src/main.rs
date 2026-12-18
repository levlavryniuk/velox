//! The `velox` binary: CLI arguments, first-party plugin wiring, and the Front-ends.

mod ask;
mod cargo;
mod cli;
mod config;
mod credentials;
mod docs;
mod graphics;
mod interactive;
mod interrupt;
mod keybinds;
mod plugin_cli;
mod plugins;
mod print;
mod providers;
mod self_update;
mod session;
mod setup;
mod stats;
mod table;
mod theme;

use std::process::ExitCode;

use clap::Parser;
use velox_terminal_ui::Keymap;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(front_end(cli)),
        Err(error) => print::fail(
            &format!("could not start the async runtime: {error}"),
            print::EXIT_FAILURE,
        ),
    }
}

/// The Front-end the arguments ask for.
async fn front_end(cli: cli::Cli) -> ExitCode {
    match &cli.command {
        Some(cli::Command::Docs { topic }) => return docs::run(topic),
        Some(cli::Command::Login { provider }) => {
            return with_keymap(async |keymap| {
                providers::finish(providers::log_in(&cli, provider.as_deref(), keymap).await)
            })
            .await;
        }
        Some(cli::Command::Logout { provider }) => {
            return with_keymap(async |keymap| {
                providers::finish(providers::log_out(&cli, provider.as_deref(), keymap).await)
            })
            .await;
        }
        Some(cli::Command::Models { provider, json }) => {
            return providers::finish(providers::models(&cli, provider.as_deref(), *json).await);
        }
        Some(cli::Command::Doctor) => return providers::finish(providers::doctor(&cli).await),
        Some(cli::Command::Stats { json }) => {
            return providers::finish(stats::stats(&cli, *json));
        }
        Some(cli::Command::Completions { shell }) => {
            return providers::completions(&cli, *shell).await;
        }
        Some(cli::Command::Setup) => {
            return with_keymap(async |keymap| setup::run(&cli, keymap).await).await;
        }
        Some(cli::Command::Update) => return self_update::run(),
        Some(cli::Command::Plugin(command)) => {
            return with_keymap(async |keymap| plugin_cli::run(&cli, command, keymap).await).await;
        }
        None => {}
    }
    if cli.print {
        return match setup::first_run(&cli, || keybinds::Keybinds::load().map(|it| it.keymap)).await
        {
            Some(code) => code,
            None => print::run(cli).await,
        };
    }
    // Read before anything is painted, the setup wizard included: a file that is wrong stops
    // velox here, rather than leaving the user on defaults they did not choose.
    let keybinds = match keybinds::Keybinds::load() {
        Ok(keybinds) => keybinds,
        Err(message) => return print::fail(&message, print::EXIT_USAGE),
    };
    let theme = match theme::UserTheme::load() {
        Ok(theme) => theme,
        Err(message) => return print::fail(&message, print::EXIT_USAGE),
    };
    if let Some(code) = setup::first_run(&cli, || Ok(keybinds.keymap.clone())).await {
        return code;
    }
    interactive::run(cli, keybinds, theme).await
}

/// Runs `run` with the keymap of the questions it may put to the terminal. The file is read
/// before anything is painted, and one that is wrong stops velox there. A command with no
/// terminal to ask at has no use for keys, so a file it never reads does not stop it.
async fn with_keymap(run: impl AsyncFnOnce(Keymap) -> ExitCode) -> ExitCode {
    if !ask::on_a_terminal() {
        return run(Keymap::default()).await;
    }
    match keybinds::Keybinds::load() {
        Ok(keybinds) => run(keybinds.keymap).await,
        Err(message) => print::fail(&message, print::EXIT_USAGE),
    }
}
