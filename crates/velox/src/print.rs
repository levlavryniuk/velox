//! Print mode: one prompt in, the final answer on stdout, exit code for the outcome.

use std::io::{IsTerminal, Read, Write};
use std::process::ExitCode;

use velox_core::{Config, Core, Event, RunOutcome, StartError, resolve_config_path};
use velox_protocol::Message;

use crate::cli::Cli;
use crate::plugins::first_party;

/// The run or a plugin failed.
pub(crate) const EXIT_FAILURE: u8 = 1;
/// Usage, config or credential error, before any run.
const EXIT_USAGE: u8 = 2;

pub(crate) async fn run(cli: Cli) -> ExitCode {
    if !cli.print {
        return fail(
            "interactive mode is not available yet; use `velox -p \"<prompt>\"`",
            EXIT_USAGE,
        );
    }
    let prompt = match read_prompt(cli.prompt.as_deref()) {
        Ok(Some(prompt)) => prompt,
        Ok(None) => {
            return fail(
                "no prompt: pass one as an argument or pipe it on stdin",
                EXIT_USAGE,
            );
        }
        Err(error) => return fail(&format!("could not read stdin: {error}"), EXIT_USAGE),
    };
    let config = match load_config(cli) {
        Ok(config) => config,
        Err(message) => return fail(&message, EXIT_USAGE),
    };
    let core = match Core::start(config, first_party()).await {
        Ok(core) => core,
        Err(error) => return fail(&error.to_string(), start_exit_code(&error)),
    };
    for warning in core.warnings() {
        warn(&format!("warning: {warning}"));
    }

    match answer(&core, prompt).await {
        Ok(text) => match write_answer(&text) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(&format!("could not write to stdout: {error}"), EXIT_FAILURE),
        },
        Err(message) => fail(&message, EXIT_FAILURE),
    }
}

/// The config named by `--config`, `VELOX_CONFIG` or the home default, with `--model` applied.
fn load_config(cli: Cli) -> Result<Config, String> {
    let path = resolve_config_path(
        cli.config,
        std::env::var_os("VELOX_CONFIG").map(Into::into),
        std::env::home_dir(),
    )
    .ok_or("no config file: set HOME, VELOX_CONFIG or --config")?;
    let mut config = Config::load(&path).map_err(|error| error.to_string())?;
    if cli.model.is_some() {
        config.model = cli.model;
    }
    Ok(config)
}

/// Runs `prompt` to the end and returns the final assistant text, or the failure message.
async fn answer(core: &Core, prompt: String) -> Result<String, String> {
    let mut events = core.submit(prompt).map_err(|error| error.to_string())?;
    let mut answer = String::new();
    while let Some(event) = events.recv().await {
        match event {
            Event::MessageEnd(Message::Assistant(message)) => answer = message.text(),
            Event::RunEnd(RunOutcome::Failed(error)) => return Err(error.to_string()),
            Event::RunStart
            | Event::TextDelta { .. }
            | Event::ThinkingDelta { .. }
            | Event::MessageEnd(Message::User { .. })
            | Event::RunEnd(RunOutcome::Completed) => {}
        }
    }
    Ok(answer)
}

/// The prompt: piped stdin first, then the argument. Stdin is read only when it is not a TTY.
fn read_prompt(argument: Option<&str>) -> std::io::Result<Option<String>> {
    let mut stdin = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().read_to_string(&mut stdin)?;
    }
    let stdin = stdin.trim_end_matches('\n');
    Ok(match (stdin.is_empty(), argument) {
        (true, None) => None,
        (true, Some(argument)) => Some(argument.to_owned()),
        (false, None) => Some(stdin.to_owned()),
        (false, Some(argument)) => Some(format!("{stdin}\n\n{argument}")),
    })
}

fn start_exit_code(error: &StartError) -> u8 {
    match error {
        StartError::Config(_)
        | StartError::NoModel
        | StartError::UnknownModel { .. }
        | StartError::DuplicatePlugin { .. } => EXIT_USAGE,
        StartError::ModelList { .. }
        | StartError::UnknownPlugin { .. }
        | StartError::PluginLoad { .. }
        | StartError::PluginIdMismatch { .. } => EXIT_FAILURE,
    }
}

fn write_answer(answer: &str) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(answer.as_bytes())?;
    if !answer.is_empty() && !answer.ends_with('\n') {
        stdout.write_all(b"\n")?;
    }
    stdout.flush()
}

fn warn(message: &str) {
    // Nowhere left to report a failure to write to stderr.
    writeln!(std::io::stderr(), "{message}").ok();
}

/// Reports `message` on stderr and returns `code`.
pub(crate) fn fail(message: &str, code: u8) -> ExitCode {
    warn(&format!("velox: {message}"));
    ExitCode::from(code)
}
