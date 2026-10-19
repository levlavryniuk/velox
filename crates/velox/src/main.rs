//! The `velox` binary: CLI arguments, first-party plugin wiring, and the Front-ends.

mod cli;
mod credentials;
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
        Ok(runtime) => runtime.block_on(print::run(cli)),
        Err(error) => print::fail(
            &format!("could not start the async runtime: {error}"),
            print::EXIT_FAILURE,
        ),
    }
}
