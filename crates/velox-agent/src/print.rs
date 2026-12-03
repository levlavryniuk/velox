//! Print mode: one prompt in, the final answer on stdout, exit code for the outcome.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use velox_engine::{
    Config, Core, Environment, Event, Events, HostDirs, ModelRef, RunError, RunOutcome, Selection,
    Session, StartError, Submission, Ui, UiEvent,
};
use velox_protocol::{Dialog, Message, NotifyLevel, ToolCall};

use crate::cli::{Cli, SessionChoice};
use crate::config;
use crate::credentials;
use crate::interrupt::{self, Interrupts};
use crate::plugins;
use crate::session;

/// The run or a plugin failed.
pub(crate) const EXIT_FAILURE: u8 = 1;
/// Usage, config or credential error: before any run, or a credential the provider rejected.
pub(crate) const EXIT_USAGE: u8 = 2;
/// The run was aborted by SIGINT or SIGTERM; the status a shell reports for a command killed by
/// Ctrl+C.
const EXIT_INTERRUPTED: u8 = 130;
/// How many characters of a tool call a verbose line shows.
const TOOL_LINE_LIMIT: usize = 200;

pub(crate) async fn run(cli: Cli) -> ExitCode {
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
    let verbose = cli.verbose;
    let output = if cli.json {
        Output::Messages
    } else {
        Output::Answer
    };
    let thinking = cli.thinking;
    let choice = cli.session.choice();
    let started = match start_core(cli, choice).await {
        Ok(started) => started,
        Err((message, code)) => return fail(&message, code),
    };
    for warning in started.core.warnings() {
        warn(&format!("warning: {warning}"));
    }
    // Models are listed in the background, which only a cold cache makes print mode wait for;
    // a model that cannot be had is a usage or provider failure, not a failed run.
    if let Err(error) = started.core.await_model().await {
        return fail(&error.to_string(), start_exit_code(&error));
    }
    let submission = match thinking {
        Some(level) => Submission::new(prompt).with_selection(Selection {
            level,
            ..started.core.selection()
        }),
        None => Submission::new(prompt),
    };

    match answer(&started.core, submission, verbose, output).await {
        Ok(_) if output == Output::Messages => ExitCode::SUCCESS,
        Ok(text) => match write_answer(&text) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(&format!("could not write to stdout: {error}"), EXIT_FAILURE),
        },
        Err(Stop::Aborted) => fail("aborted", EXIT_INTERRUPTED),
        Err(Stop::Run(error)) => fail(&error.to_string(), run_exit_code(&error)),
        Err(Stop::Failed(message)) => fail(&message, EXIT_FAILURE),
    }
}

/// What print mode writes to stdout.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    /// The final answer, once the run has ended.
    Answer,
    /// One JSON line per message added to the conversation, as it is added.
    Messages,
}

/// Why a run produced no answer.
enum Stop {
    /// A signal aborted it.
    Aborted,
    /// The run itself failed.
    Run(RunError),
    /// It failed, for this reason.
    Failed(String),
}

/// What starting a Core gives a Front-end to work with.
pub(crate) struct Started {
    pub(crate) core: Core,
    pub(crate) environment: Environment,
    /// The conversation the session was opened with, which the TUI shows above the prompt.
    pub(crate) history: Vec<Message>,
    /// The config file the Core was started from, which `/reload` reads again.
    pub(crate) config_path: PathBuf,
}

/// Starts a Core from the config, the session `choice` names and the flags; on failure, the
/// message and exit code to report.
pub(crate) async fn start_core(cli: Cli, choice: SessionChoice) -> Result<Started, (String, u8)> {
    let model_flag = cli.model;
    let (mut config, config_path) =
        load_config(cli.config.as_deref()).map_err(|message| (message, EXIT_USAGE))?;
    let saving = !matches!(choice, SessionChoice::Ephemeral);
    let mut environment = Environment::detect().map_err(|error| {
        (
            format!("could not read the working directory: {error}"),
            EXIT_FAILURE,
        )
    })?;
    let host = HostDirs::from_process();
    environment.data_dir = config.data_dir(&host);
    environment.cache_dir = host.cache_dir();
    environment.config_path = Some(config_path.clone());
    environment.appended_prompt = cli.append_system_prompt;
    let session = session::open(choice, &config, &environment.cwd)
        .map_err(|message| (message, EXIT_USAGE))?;
    config.model = chosen_model(model_flag, &session, config.model);
    let registry = plugins::registry(&config);
    let credentials = credentials::store(&config).map_err(|message| (message, EXIT_USAGE))?;
    let history = session.messages().to_vec();
    let store = saving
        .then(|| session::store(&config))
        .transpose()
        .map_err(|message| (message, EXIT_USAGE))?;
    let core = Core::start(config, registry, environment.clone(), session, credentials)
        .await
        .map_err(|error| (error.to_string(), start_exit_code(&error)))?;
    let core = match store {
        Some(store) => core.with_session_store(store),
        None => core,
    };
    Ok(Started {
        core,
        environment,
        history,
        config_path,
    })
}

/// The model for this run: `--model`, else the one the resumed session used, else the config's.
fn chosen_model(
    flag: Option<ModelRef>,
    session: &Session,
    configured: Option<ModelRef>,
) -> Option<ModelRef> {
    flag.or_else(|| session.model().map(|used| used.model.clone()))
        .or(configured)
}

/// The config named by `--config`, `VELOX_CONFIG` or the home default, and where it is.
pub(crate) fn load_config(flag: Option<&Path>) -> Result<(Config, PathBuf), String> {
    let path = config::path(flag)?;
    let config = Config::load(&path).map_err(|error| error.to_string())?;
    Ok((config, path))
}

/// Runs `submission` to the end and returns the final assistant text.
///
/// A run a plugin chains after it, with `NextRun`, is followed, and the answer is the last one's.
/// With `verbose`, each tool call is reported on stderr as it starts. SIGINT or SIGTERM aborts
/// the run, which is given the time it needs to stop; a second signal gives up on that. A
/// subagent's run is aborted the same way once the velox that started it is gone.
///
/// Print mode has no one to ask: it draws no dialog, so the tools that ask the user are not
/// offered and a plugin's dialogs are never shown. What plugins show (apart from notifications,
/// which go to stderr) is ignored.
async fn answer(
    core: &Core,
    submission: Submission,
    verbose: bool,
    output: Output,
) -> Result<String, Stop> {
    let mut ui = core.take_ui(&[]).unwrap_or_default();
    let mut interrupts = Interrupts::listen()
        .map_err(|error| Stop::Failed(format!("could not listen for signals: {error}")))?;
    let mut events = core
        .submit(submission)
        .map_err(|error| Stop::Failed(error.to_string()))?;
    let mut answer = String::new();
    let mut aborting = false;
    let orphaned = interrupt::orphaned();
    tokio::pin!(orphaned);
    loop {
        tokio::select! {
            next = events.recv() => {
                let Some(event) = next else {
                    // A plugin that queued a run has it started before this one's end is
                    // announced, so it is there to be taken by now, or there is none.
                    let Some(next) = chained(core).await else {
                        show_what_is_waiting(&mut ui, verbose);
                        return Ok(answer);
                    };
                    events = next;
                    continue;
                };
                if let Some(stop) = present(event, &mut answer, verbose, output) {
                    return Err(stop);
                }
            }
            event = ui.next() => show_ui(event, verbose),
            () = interrupts.next() => {
                if aborting {
                    return Err(Stop::Aborted);
                }
                aborting = true;
                core.abort();
            }
            () = &mut orphaned, if !aborting => {
                aborting = true;
                core.abort();
            }
        }
    }
}

/// Shows what plugins sent while the run was ending, which the loop had not got to yet.
fn show_what_is_waiting(ui: &mut Ui, verbose: bool) {
    while let Some(event) = ui.try_next() {
        show_ui(event, verbose);
    }
}

/// Reports a plugin's notifications and the dialogs it was not shown on stderr. Warnings and
/// errors are always reported, and with `verbose` every level is. Statuses and widgets have no
/// place on a stream and are dropped, as are the notices of a login that print mode never
/// starts.
fn show_ui(event: UiEvent, verbose: bool) {
    match event {
        UiEvent::Notify { level, text, .. } => {
            if verbose || level != NotifyLevel::Info {
                warn(&format!("{}: {text}", level_name(level)));
            }
        }
        UiEvent::Unshown { plugin, dialog } => warn(&unshown_dialog_note(&plugin, &dialog)),
        // Print mode draws no dialog, so none arrives to be asked.
        UiEvent::Ask(_)
        | UiEvent::Status { .. }
        | UiEvent::Widget { .. }
        | UiEvent::Login { .. } => {}
    }
}

fn level_name(level: NotifyLevel) -> &'static str {
    match level {
        NotifyLevel::Info => "info",
        NotifyLevel::Warning => "warning",
        NotifyLevel::Error => "error",
    }
}

/// The stderr note for a dialog that print mode did not show, so a run that behaved differently
/// than the plugin hoped can be explained.
fn unshown_dialog_note(plugin: &str, dialog: &Dialog) -> String {
    format!(
        "note: plugin `{plugin}` asked \"{}\": not shown, print mode cannot ask",
        dialog.title()
    )
}

/// The run a plugin chained after the one that just ended, if it did.
async fn chained(core: &Core) -> Option<Events> {
    tokio::time::timeout(Duration::ZERO, core.next_started_run())
        .await
        .ok()
}

/// Takes in one event of the run: keeps the answer, writes what stdout and stderr get, and
/// returns why the run ended when it did not complete.
fn present(event: Event, answer: &mut String, verbose: bool, output: Output) -> Option<Stop> {
    match event {
        Event::MessageEnd(message) => {
            if output == Output::Messages
                && let Err(error) = write_message(&message)
            {
                return Some(Stop::Failed(format!("could not write to stdout: {error}")));
            }
            if let Message::Assistant(message) = message {
                *answer = message.text();
            }
        }
        Event::ToolStart { call, .. } if verbose => warn(&tool_line(&call)),
        Event::Warning { text } => warn(&format!("warning: {text}")),
        Event::RunEnd(RunOutcome::Aborted) => return Some(Stop::Aborted),
        Event::RunEnd(RunOutcome::Failed(error)) => return Some(Stop::Run(error)),
        Event::ToolStart { .. }
        | Event::RunStart
        | Event::TextDelta { .. }
        | Event::ThinkingDelta { .. }
        | Event::ToolProgress { .. }
        | Event::ToolEnd { .. }
        | Event::RunEnd(RunOutcome::Completed) => {}
    }
    None
}

/// Writes `message` to stdout as one JSON line, at once, so that a reader follows the run.
fn write_message(message: &Message) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, message)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

/// The default verbose line for a tool call: its name and compact arguments, cut to one
/// screen-friendly length.
fn tool_line(call: &ToolCall) -> String {
    let line = format!("{} {}", call.name, call.args);
    match line.char_indices().nth(TOOL_LINE_LIMIT) {
        Some((cut, _)) => format!("{}…", line.get(..cut).unwrap_or(&line)),
        None => line,
    }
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
        | StartError::Credentials(_)
        | StartError::NoModel
        | StartError::UnknownModel { .. }
        | StartError::DuplicatePlugin { .. }
        | StartError::NoPluginsDir { .. } => EXIT_USAGE,
        StartError::ModelList { .. }
        | StartError::UnknownPlugin { .. }
        | StartError::PluginSpawn { .. }
        | StartError::PluginBuild { .. }
        | StartError::PluginLoad { .. }
        | StartError::PluginIdMismatch { .. } => EXIT_FAILURE,
    }
}

/// A credential that fails part-way is a credential error like one missing at the start, so that
/// whoever runs `vx` knows retrying cannot help.
fn run_exit_code(error: &RunError) -> u8 {
    match error {
        RunError::Credential(_) => EXIT_USAGE,
        RunError::Provider(_)
        | RunError::ContextOverflow(_)
        | RunError::Model(_)
        | RunError::IncompleteStream
        | RunError::Session(_) => EXIT_FAILURE,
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

pub(crate) fn warn(message: &str) {
    // Nowhere left to report a failure to write to stderr.
    writeln!(std::io::stderr(), "{message}").ok();
}

/// Writes `text` and a newline to stdout, which is for what a command is run to get.
pub(crate) fn out(text: &str) {
    // Nowhere left to report a failure to write to stdout.
    writeln!(std::io::stdout().lock(), "{text}").ok();
}

/// Reports `message` on stderr and returns `code`.
pub(crate) fn fail(message: &str, code: u8) -> ExitCode {
    warn(&format!("vx: {message}"));
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use velox_engine::Cancel;
    use velox_test_fakes::{CALLS_ID, Harness, calls_plugin};

    use super::*;

    #[tokio::test]
    async fn a_run_a_plugin_chains_is_followed_and_its_answer_is_the_one_printed() {
        let mut harness = Harness::with_plugins(vec![(CALLS_ID, calls_plugin())]).await;
        let (core, provider) = harness.parts();

        let script = async {
            let first = provider.next_request().await.unwrap();
            core.run_command("next", "and again", &Cancel::new())
                .await
                .unwrap();
            // The message is queued behind the run in progress, which is still streaming.
            tokio::time::sleep(Duration::from_millis(100)).await;
            first.text("first");
            first.finish();
            let second = provider.next_request().await.unwrap();
            assert_eq!(
                second.request().messages.last(),
                Some(&Message::user("and again"))
            );
            second.text("second");
            second.finish();
        };
        let (printed, ()) = tokio::join!(
            answer(core, Submission::new("go"), false, Output::Answer),
            script
        );

        assert!(matches!(printed.as_deref(), Ok("second")));
    }
}
