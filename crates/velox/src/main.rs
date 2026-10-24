//! The `velox` binary: CLI arguments, first-party plugin wiring, and the Front-ends.

mod ask;
mod cli;
mod config;
mod credentials;
mod docs;
mod interactive;
mod interrupt;
mod plugin_cli;
mod plugins;
mod print;
mod session;
mod setup;

use std::process::ExitCode;

use clap::Parser;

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
        Some(cli::Command::Setup) => return setup::run(&cli).await,
        Some(cli::Command::Plugin(command)) => return plugin_cli::run(&cli, command).await,
        None => {}
    }
    if let Some(code) = setup::first_run(&cli).await {
        return code;
    }
    if cli.print {
        print::run(cli).await
    } else {
        interactive::run(cli).await
    }
}
