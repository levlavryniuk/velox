//! Interactive mode: the TUI over a Core.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use velox_terminal_ui::{EditorEnv, Herdr, Keymap, Multiplexer, Options, SystemClipboard, Theme};

use crate::ask;
use crate::cli::{Cli, SessionChoice};
use crate::graphics;
use crate::keybinds::Keybinds;
use crate::plugins;
use crate::print;
use crate::session;
use crate::theme::UserTheme;

/// Runs the interactive Front-end until the user quits.
pub(crate) async fn run(cli: Cli, keybinds: Keybinds, theme: UserTheme) -> ExitCode {
    let choice = match resolve(
        &cli.session.choice(),
        &cli,
        &keybinds.keymap,
        theme.theme.clone(),
    )
    .await
    {
        Ok(Some(choice)) => choice,
        Ok(None) => return ExitCode::SUCCESS,
        Err((message, code)) => return print::fail(&message, code),
    };
    let started = match print::start_core(cli, choice).await {
        Ok(started) => started,
        Err((message, code)) => return print::fail(&message, code),
    };
    // Raw mode can be entered when only stdin is a terminal, and the TUI then has nothing to
    // draw on: stdout has to be one too.
    if !ask::on_a_terminal() {
        return print::fail(
            "interactive mode needs a terminal: use --print (-p) to run a prompt without one",
            print::EXIT_FAILURE,
        );
    }
    let displays = started.core.tool_displays(&started.history).await;
    let multiplexer = multiplexer(started.config_path.clone());
    let options = Options {
        cwd: started.environment.cwd.clone(),
        home: started.environment.home.clone(),
        history: started.history,
        displays,
        config_path: Some(started.config_path),
        presets: plugins::PRESETS.to_vec(),
        keymap: keybinds.keymap,
        keybinds_path: keybinds.path,
        theme: theme.theme,
        theme_path: theme.path,
        editor: EditorEnv::from_process(),
        clipboard: Arc::new(SystemClipboard),
        graphics: graphics::support(),
        multiplexer,
    };
    match velox_terminal_ui::run(&started.core, options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => print::fail(
            &format!("the terminal failed: {error}"),
            print::EXIT_FAILURE,
        ),
    }
}

/// The multiplexer this process runs in a pane of, when it is one velox reports to: herdr, which
/// resumes a Session with the config file at `config`.
fn multiplexer(config: PathBuf) -> Option<Arc<dyn Multiplexer>> {
    let herdr = Herdr::from_env(|name| std::env::var(name).ok(), Some(config))?;
    Some(Arc::new(herdr))
}

/// The session to start with: what the flags say, or what the user picks when they asked to
/// choose. `None` when they chose nothing.
async fn resolve(
    choice: &SessionChoice,
    cli: &Cli,
    keymap: &Keymap,
    theme: Theme,
) -> Result<Option<SessionChoice>, (String, u8)> {
    let SessionChoice::Pick = choice else {
        return Ok(Some(choice.clone()));
    };
    let (config, _) = print::load_config(cli.config.as_deref())
        .map_err(|message| (message, print::EXIT_USAGE))?;
    let cwd = std::env::current_dir().map_err(|error| {
        (
            format!("could not read the working directory: {error}"),
            print::EXIT_FAILURE,
        )
    })?;
    let sessions = session::list(&config, &cwd).map_err(|message| (message, print::EXIT_USAGE))?;
    if sessions.is_empty() {
        return Err((
            "there is no earlier session in this directory".to_owned(),
            print::EXIT_USAGE,
        ));
    }
    let picked = velox_terminal_ui::pick_session(&sessions, keymap, theme)
        .await
        .map_err(|error| (format!("the terminal failed: {error}"), print::EXIT_FAILURE))?;
    Ok(picked.map(SessionChoice::Id))
}
