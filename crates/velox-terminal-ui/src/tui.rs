//! Driving the TUI: the terminal's setup, and the loop between the keyboard, the Core and the
//! screen.

use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::Event as Input;
use futures_util::{Stream, StreamExt};
use tokio::time::{MissedTickBehavior, interval};
use velox_engine::{
    AuthError, Core, Event, Events, Preset, RunError, RunOutcome, Selection, SteerError,
    ToolDisplay, UiEvent,
};
use velox_protocol::{AuthMethod, LoginNotice, Message, ProviderErrorKind};

use crate::app::{Action, App};
use crate::background::{Commands, Completing, Finished};
use crate::dialog::{Dialog, Outcome};
use crate::draft_file::DraftFile;
use crate::enable::{EnableError, Enabled};
use crate::external_editor::EditorEnv;
use crate::footer::Footer;
use crate::keymap::Keymap;
use crate::paths::Roots;
use crate::screen::{Screen, Size};
use crate::style::Line;
use crate::terminal::{self, StdTerminal};

/// How often the spinner moves while a run is in progress.
const SPINNER_INTERVAL: Duration = Duration::from_millis(100);

/// What the TUI shows that the Core does not tell it.
pub struct Options {
    /// The working directory, for the footer.
    pub cwd: PathBuf,
    /// The home directory, which the footer writes as `~`.
    pub home: Option<PathBuf>,
    /// The messages of the session being resumed, which are shown above the first prompt.
    pub history: Vec<Message>,
    /// How the plugins render the tool calls of `history`, by call id; see
    /// [`Core::tool_displays`].
    pub displays: HashMap<String, ToolDisplay>,
    /// The config file `/reload` reads again and `/login` adds providers to; `None` when there is
    /// none.
    pub config_path: Option<PathBuf>,
    /// The providers `/login` offers to set up when the config does not have them yet.
    pub presets: Vec<Preset>,
    /// The keybindings in effect.
    pub keymap: Keymap,
    /// The file `/reload` reads the keymap from again; `None` when there is none.
    pub keybinds_path: Option<PathBuf>,
    /// The editor the environment names, which the draft is edited in on request.
    pub editor: EditorEnv,
}

/// What the TUI needs of the terminal besides drawing on it: what the user does, and a way to
/// hand the terminal to a pager or the user's editor.
pub trait Terminal: Stream<Item = io::Result<Input>> + Unpin {
    /// Shows `text` in a pager, which has the terminal until it exits. `text` carries ANSI
    /// styling and has no line wrapping of its own.
    fn page(&mut self, text: &str) -> impl Future<Output = io::Result<()>>;

    /// Gives the terminal to another program, which reads the keys and draws on it until it is
    /// [taken back](Self::take_back): no key is read here meanwhile, and the terminal is left in
    /// the shell's mode.
    ///
    /// # Errors
    ///
    /// Fails when the terminal could not be left; the program is not to be started then.
    fn hand_off(&mut self) -> io::Result<()>;

    /// Takes the terminal back from the program it was handed to, and returns the size it has
    /// now, which that program may have changed.
    ///
    /// # Errors
    ///
    /// Fails when the terminal could not be put back in the mode the TUI needs; it is not to be
    /// drawn on or read then.
    fn take_back(&mut self) -> io::Result<Size>;

    /// Opens `url` in the user's browser, without waiting for it.
    ///
    /// # Errors
    ///
    /// Fails when no browser could be started.
    fn open(&mut self, url: &str) -> io::Result<()>;
}

/// The app and the screen it draws on.
pub(crate) struct Tui<W> {
    pub(crate) app: App,
    pub(crate) screen: Screen<W>,
    /// What the user has chosen for their next message. Every message they submit carries it
    /// until a run has taken the messages it went with and runs on it.
    pub(crate) staged: Option<Selection>,
}

impl<W: Write> Tui<W> {
    fn start(out: W, size: Size, core: &Core, options: &Options) -> io::Result<Self> {
        let footer = Footer::new(
            &options.cwd,
            options.home.as_deref(),
            &core.selection(),
            core.model().as_ref(),
        );
        let mut app = App::new(
            options.keymap.clone(),
            Roots::new(&options.cwd, options.home.as_deref()),
            footer,
            core.commands(),
            core.plugins(),
        );
        app.restart(&options.history, &options.displays);
        for warning in core.warnings() {
            app.warn(warning);
        }
        let mut tui = Self {
            app,
            screen: Screen::new(out, size),
            staged: None,
        };
        tui.present()?;
        Ok(tui)
    }

    /// Applies an input, and returns what the user asked for that the TUI cannot do itself.
    /// A resize is only noted: the caller debounces the redraw, because the terminal repaints
    /// what it holds as it re-wraps, and drawing before it has finished paints from an anchor
    /// that no longer exists.
    fn input(&mut self, input: Input) -> Option<Action> {
        let width = usize::from(self.screen.size().width);
        match input {
            Input::Key(key) => self.app.on_key(key, width),
            Input::Paste(text) => {
                self.app.on_paste(&text);
                None
            }
            Input::Resize(width, height) => {
                self.screen.resize(Size { width, height });
                None
            }
            Input::FocusGained | Input::FocusLost | Input::Mouse(_) => None,
        }
    }

    fn event(&mut self, core: &Core, event: Event) {
        // A run waits for the model to be listed before it takes the user's message, so the
        // footer can have the model's details by then.
        let model_may_be_known = matches!(event, Event::MessageEnd(Message::User { .. }));
        // A run that could not adopt the selection it was given fails on it; sending it again
        // with the next message would only fail the same way.
        if matches!(event, Event::RunEnd(RunOutcome::Failed(RunError::Model(_)))) {
            self.staged = None;
            self.show_footer(core);
        }
        self.app.on_event(event);
        if model_may_be_known {
            self.show_footer(core);
        }
    }

    fn tick(&mut self) {
        self.app.tick();
    }

    fn submit_failed(&mut self, reason: &str) {
        self.app.submit_failed(reason);
    }

    /// A plugin command, a login or setting a provider up ended: the user is told how. Setting
    /// a provider up goes on to the login that follows it, which is returned.
    fn finished(&mut self, core: &Core, finished: Finished) -> Option<Action> {
        match finished {
            Finished::Command(result) => self
                .app
                .command_finished(result.err().map(|error| error.to_string())),
            Finished::Login { provider, result } => self.login_finished(&provider, result),
            Finished::Enabled { label, result } => return self.enabled(core, label, result),
        }
        None
    }

    fn enabled(
        &mut self,
        core: &Core,
        label: &str,
        result: Result<Enabled, EnableError>,
    ) -> Option<Action> {
        let enabled = match result {
            Ok(enabled) => enabled,
            Err(EnableError::GaveUp) => {
                self.app.command_finished(None);
                self.app.notice("Not set up");
                return None;
            }
            Err(EnableError::Failed(message)) => {
                self.app.command_finished(Some(message));
                return None;
            }
        };
        self.app.command_finished(None);
        self.refresh(core, &enabled.warnings);
        self.app.notice(&format!("Set up {label}"));
        let Some(login) = enabled.login else {
            self.app
                .notice("It needs no login: pick one of its models with /model");
            return None;
        };
        match Dialog::after_login_chosen(login) {
            Outcome::Chose(action) => Some(action),
            Outcome::Next(dialog) => {
                self.app.open(dialog);
                None
            }
            Outcome::Open | Outcome::Closed | Outcome::Meanwhile(_) | Outcome::Amend { .. } => None,
        }
    }

    fn login_finished(&mut self, provider: &str, result: Result<(), AuthError>) {
        match result {
            Ok(()) => {
                self.app.command_finished(None);
                self.app.notice(&format!("Logged in to {provider}"));
            }
            // A user who gave up knows it.
            Err(AuthError::Failed(cause)) if cause.kind == ProviderErrorKind::Cancelled => {
                self.app.command_finished(None);
                self.app.notice("Login cancelled");
            }
            Err(error) => self.app.command_finished(Some(error.to_string())),
        }
    }

    /// Takes in what a plugin shows or asks. A page to sign in at is opened in the browser as
    /// well as shown, which is no use to a user who has no browser here, so it stays on screen.
    fn on_ui(&mut self, terminal: &mut impl Terminal, event: UiEvent) {
        let opened = if let UiEvent::Login {
            notice: LoginNotice::AuthUrl { url, .. },
            ..
        } = &event
        {
            terminal.open(url).err()
        } else {
            None
        };
        self.app.on_ui(event);
        if let Some(error) = opened {
            self.app
                .warn(&format!("could not open the browser: {error}"));
        }
    }

    /// Shows `lines` in the pager, with the live area out of the way, and brings it back after.
    async fn page(&mut self, terminal: &mut impl Terminal, lines: &[Line]) -> io::Result<()> {
        self.screen.erase_live()?;
        let text: Vec<String> = lines.iter().map(Line::to_ansi).collect();
        if let Err(error) = terminal.page(&text.join("\n")).await {
            self.app.warn(&format!("could not open the pager: {error}"));
        }
        self.present()
    }

    /// Edits `draft` in the user's editor, which has the terminal until it exits, and brings the
    /// screen back after. What the editor hands back is the draft, unsent; whatever goes wrong,
    /// the draft stays as it was and the user is told why.
    async fn edit_draft(
        &mut self,
        terminal: &mut impl Terminal,
        options: &Options,
        draft: &str,
    ) -> io::Result<()> {
        let editor = match options.editor.command() {
            Ok(editor) => editor,
            Err(error) => {
                self.app.fail(&error.to_string());
                return self.present();
            }
        };
        let file = match DraftFile::create(draft) {
            Ok(file) => file,
            Err(message) => {
                self.app.fail(&message);
                return self.present();
            }
        };
        self.screen.erase_live()?;
        let exit = match terminal.hand_off() {
            Ok(()) => editor.run(file.path(), &options.cwd).await,
            Err(error) => Err(error),
        };
        let size = match terminal.take_back() {
            Ok(size) => size,
            Err(error) => {
                let kept = file.retain();
                return Err(io::Error::other(format!(
                    "could not take the terminal back from the editor: {error}; \
                     the draft is kept in {kept}"
                )));
            }
        };
        self.screen.replay(size);
        let settled = file.settle(&editor, exit);
        if let Some(text) = settled.replacement {
            self.app.edited_externally(&text);
        }
        if let Some(failure) = settled.failure {
            self.app.fail(&failure);
        }
        if let Some(warning) = settled.warning {
            self.app.warn(&warning);
        }
        self.present()
    }

    /// Writes what is new into scrollback and brings the live area up to date.
    pub(crate) fn present(&mut self) -> io::Result<()> {
        let commits = self.app.take_commits();
        let size = self.screen.size();
        let live = self
            .app
            .live(usize::from(size.width), usize::from(size.height));
        self.screen.present(&commits, &live)
    }

    /// Starts the plugin command `name`, or says one is already running.
    pub(crate) fn start_command(
        &mut self,
        commands: &mut Commands<'_>,
        name: String,
        args: String,
    ) {
        let started = name.clone();
        self.started(commands.start(name, args), &started);
    }

    /// Starts logging in, or says a command is already running.
    pub(crate) fn start_login(
        &mut self,
        commands: &mut Commands<'_>,
        provider: String,
        method: AuthMethod,
    ) {
        self.started(commands.start_login(provider, method), "login");
    }

    /// Starts setting up the provider of `preset`, or says a command is already running.
    pub(crate) fn start_enable(
        &mut self,
        commands: &mut Commands<'_>,
        path: Option<PathBuf>,
        preset: Preset,
    ) {
        let label = preset.label;
        self.started(commands.start_enable(path, preset), label);
    }

    /// Shows that the command `name` runs, if it was started, and otherwise why not.
    fn started(&mut self, started: bool, name: &str) {
        if started {
            self.app.command_started(name);
        } else {
            self.app.fail_busy();
        }
    }

    /// Erases the live area, leaving the terminal to the shell.
    fn finish(mut self) -> io::Result<()> {
        self.screen.clear_live()
    }
}

/// Runs the interactive Front-end on the terminal until the user quits.
///
/// # Errors
///
/// Returns the error when the terminal cannot be set up, read or written.
pub async fn run(core: &Core, options: Options) -> io::Result<()> {
    let raw_mode = terminal::RawMode::enter()?;
    let (width, height) = crossterm::terminal::size()?;
    let result = run_with(
        core,
        options,
        Size { width, height },
        StdTerminal::new(),
        io::stdout(),
    )
    .await;
    drop(raw_mode);
    result
}

/// Runs the interactive Front-end on any `terminal` and `out`, for a screen of `size`. [`run`]
/// is this with the real terminal; tests give it a scripted keyboard and an emulator.
///
/// # Errors
///
/// Returns the error when `terminal` fails or `out` cannot be written.
pub async fn run_with<T, W>(
    core: &Core,
    options: Options,
    size: Size,
    mut terminal: T,
    out: W,
) -> io::Result<()>
where
    T: Terminal,
    W: Write,
{
    let mut tui = Tui::start(out, size, core, &options)?;
    let mut events: Option<Events> = None;
    let mut ui = core.take_ui().unwrap_or_default();
    let mut completing = Completing::new(core);
    let mut commands = Commands::new(core);
    let mut spinner = interval(SPINNER_INTERVAL);
    spinner.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut resize_due: Option<Instant> = None;
    loop {
        let redraw = resize_due.is_none();
        tokio::select! {
            next = terminal.next() => {
                let Some(next) = next else { break };
                let next = next?;
                if let Input::Resize(..) = next {
                    tui.input(next);
                    resize_due = Some(Instant::now() + RESIZE_DEBOUNCE);
                } else {
                    match tui.input(next) {
                        Some(Action::Quit) => break,
                        Some(Action::Page(lines)) => tui.page(&mut terminal, &lines).await?,
                        Some(Action::EditDraft(draft)) => {
                            tui.edit_draft(&mut terminal, &options, &draft).await?;
                        }
                        Some(Action::Submit(text)) => match core.submit(tui.submission(text)) {
                            Ok(started) => events = Some(started),
                            Err(error) => tui.submit_failed(&error.to_string()),
                        },
                        // A steer that finds the run over stays queued, and returns to the
                        // editor with the rest when the run's end is shown.
                        Some(Action::Steer(text)) => {
                            if let Err(SteerError::Skill(error)) =
                                core.steer(tui.submission(text.clone())).await
                            {
                                tui.app.steer_refused(&text, &error.to_string());
                            }
                        }
                        Some(Action::Abort) => core.abort(),
                        Some(Action::Amend { index, text }) => {
                            if let Some(started) = tui.amend(core, index, text).await? {
                                events = Some(started);
                            }
                        }
                        Some(action) => tui.carry_out(core, &options, &mut commands, action).await?,
                        None => {}
                    }
                    completing.want(tui.app.wanted_completion());
                    if resize_due.is_none() {
                        tui.present()?;
                    }
                }
            }
            next = next_event(&mut events) => match next {
                Some(event) => {
                    tui.event(core, event);
                    if redraw {
                        tui.present()?;
                    }
                }
                None => events = None,
            },
            event = ui.next() => {
                tui.on_ui(&mut terminal, event);
                if redraw {
                    tui.present()?;
                }
            }
            // A run a plugin started; only one run exists, so it comes after the one shown now.
            started = core.next_started_run(), if events.is_none() => events = Some(started),
            (wanted, answers) = completing.next() => {
                tui.app.completed(&wanted, answers);
                if redraw {
                    tui.present()?;
                }
            }
            finished = commands.finished() => {
                // What the command or login said before it ended is shown before how it ended.
                while let Some(event) = ui.try_next() {
                    tui.on_ui(&mut terminal, event);
                }
                if let Some(next) = tui.finished(core, finished) {
                    tui.carry_out(core, &options, &mut commands, next).await?;
                }
                if redraw {
                    tui.present()?;
                }
            }
            _ = spinner.tick(), if tui.app.needs_spinner() => {
                tui.tick();
                if redraw {
                    tui.present()?;
                }
            }
            () = sleep_until(resize_due), if !redraw => {
                resize_due = None;
                tui.present()?;
            }
        }
    }
    tui.finish()
}

/// How long to let the terminal finish re-wrapping after a resize before drawing again.
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(150);

/// Waits out the resize debounce, or never when there is none pending.
async fn sleep_until(due: Option<Instant>) {
    match due {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

/// The next event of the run in progress; never, when there is none.
async fn next_event(events: &mut Option<Events>) -> Option<Event> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}
