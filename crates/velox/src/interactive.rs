//! Interactive mode: the TUI over a Core.

use std::process::ExitCode;

use velox_tui::Options;

use crate::cli::Cli;
use crate::print;

/// Runs the interactive Front-end until the user quits.
pub(crate) async fn run(cli: Cli) -> ExitCode {
    let started = match print::start_core(cli).await {
        Ok(started) => started,
        Err((message, code)) => return print::fail(&message, code),
    };
    for warning in started.core.warnings() {
        print::warn(&format!("warning: {warning}"));
    }
    let options = Options {
        cwd: started.environment.cwd.clone(),
        home: started.environment.home.clone(),
        history: started.history,
    };
    match velox_tui::run(&started.core, options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => print::fail(
            &format!("the terminal failed: {error}"),
            print::EXIT_FAILURE,
        ),
    }
}
