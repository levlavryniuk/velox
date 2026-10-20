//! The `velox` binary: CLI arguments, first-party plugin wiring, and the Front-ends.

mod cli;
mod credentials;
mod interactive;
mod interrupt;
mod plugins;
mod print;
mod session;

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
    if cli.print {
        print::run(cli).await
    } else {
        interactive::run(cli).await
    }
}
