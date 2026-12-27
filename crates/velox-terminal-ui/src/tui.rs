//! Driving the TUI: the terminal's setup, and the loop between the keyboard and the mouse, the
//! Core and the screen.

use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use crossterm::event::{Event as Input, MouseEvent};
use futures_util::Stream;
use tokio::time::{MissedTickBehavior, interval};
use velox_engine::{
    AuthError, Core, Event, Preset, RunError, RunOutcome, Selection, SteerError, ToolDisplay,
    UiEvent,
};
use velox_protocol::{AuthMethod, LoginNotice, Message, ProviderErrorKind};

use crate::app::{Action, App};
use crate::backdrop::Backdrop;
use crate::background::{Background, Commands, Finished, Happened};
use crate::canvas::Canvas;
use crate::clipboard::Clipboard;
use crate::console::{Console, Heard};
use crate::dialog::{Dialog, Outcome};
use crate::draft_store::DraftStore;
use crate::enable::{EnableError, Enabled};
use crate::external_editor::EditorEnv;
use crate::footer::Footer;
use crate::geometry::Size;
use crate::graphics::{Graphics, GraphicsSupport};
use crate::image;
use crate::keymap::Keymap;
use crate::multiplexer::{Multiplexer, PaneReport};
use crate::paths::Roots;
use crate::program_status::{self, ProgramStatus};
use crate::style::{Figure, Line};
use crate::terminal::{self, StdTerminal};
use crate::terminal_background::Rgb;
use crate::theme::Theme;
use crate::view::{Layout, View};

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
    /// The colours the TUI draws in.
    pub theme: Theme,
    /// The file `/reload` reads the theme from again; `None` when there is none.
    pub theme_path: Option<PathBuf>,
    /// The editor the environment names, which the draft is edited in on request.
    pub editor: EditorEnv,
    /// Where an image to attach to the draft is read from.
    pub clipboard: Arc<dyn Clipboard>,
    /// Whether the terminal draws tool-output images as Thumbnails, and how it is reached.
    pub graphics: GraphicsSupport,
    /// The multiplexer velox runs in a pane of, which is told what velox is doing and which
    /// Session it has open; `None` when there is none to tell.
    pub multiplexer: Option<Arc<dyn Multiplexer>>,
}

/// What the process is told from outside the terminal, besides the request to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// The process was continued, though it never stopped itself: something else stopped it, and
    /// what is on the terminal cannot be trusted.
    Continue,
    /// The process is asked to end: the TUI gives the terminal back and exits.
    Terminate,
}

/// Whether the TUI goes on after what the user asked for.
enum Flow {
    Go,
    Quit,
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

    /// How long to wait for the terminal to say what its background is, which is how the TUI
    /// tells a light terminal from a dark one. `None`, as it is unless a terminal says otherwise,
    /// when the terminal's background can neither be asked for nor set: the TUI leaves it alone.
    fn background_wait(&self) -> Option<Duration> {
        None
    }

    /// Gives the terminal back to the shell for good, which is on its own screen, in its own
    /// mode: no key is read after. A terminal with nothing to give back, as it is unless a
    /// terminal says otherwise, is left as it is.
    ///
    /// # Errors
    ///
    /// Fails when the terminal could not be left.
    fn release(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Tells the terminal what puts its background right again, while the TUI has changed it,
    /// and `None` when it has not. The terminal sends it if the TUI is gone before it could: a
    /// crash, or the process being ended.
    fn guard_background(&mut self, _restore: Option<&[u8]>) {}

    /// Ready when the process is asked to stop by something other than a key, such as
    /// `kill -TSTP` or the shell's job control, which stops a program and what it started
    /// together. The TUI answers with [`stop`](Self::stop). A terminal that is not told of it is
    /// never ready.
    fn poll_stop(&mut self, _cx: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }

    /// Stops the process, with the terminal in the shell's hands, and returns once it has been
    /// continued.
    ///
    /// # Errors
    ///
    /// Fails when the process could not be stopped.
    fn stop(&mut self) -> impl Future<Output = io::Result<()>> {
        std::future::ready(Ok(()))
    }

    /// Ready when the process is told something else that matters to the TUI. A terminal that is
    /// not told of it is never ready.
    fn poll_signal(&mut self, _cx: &mut Context<'_>) -> Poll<Signal> {
        Poll::Pending
    }

    /// The width and height of a cell in pixels, which Thumbnails are shaped by; `None`, as it is
    /// unless a terminal says otherwise, when the terminal does not say.
    fn cell_pixels(&self) -> Option<(u16, u16)> {
        None
    }

    /// Opens `url` in the user's browser, without waiting for it.
    ///
    /// # Errors
    ///
    /// Fails when no browser could be started.
    fn open(&mut self, url: &str) -> io::Result<()>;
}

/// The app, the screen it draws on and what is on show of it.
pub(crate) struct Tui<W> {
    pub(crate) app: App,
    pub(crate) canvas: Canvas<W>,
    pub(crate) view: View,
    /// What the user has chosen for their next message. Every message they submit carries it
    /// until a run has taken the messages it went with and runs on it.
    pub(crate) staged: Option<Selection>,
    /// The terminal's background, when the TUI sets it; `None` when the terminal cannot be asked.
    pub(crate) backdrop: Option<Backdrop>,
    /// What the terminal was last told velox is doing.
    reported: Option<ProgramStatus>,
    /// The multiplexer velox runs in a pane of, when there is one to tell.
    multiplexer: Option<Arc<dyn Multiplexer>>,
    /// What the multiplexer was last told; `None` when it is to be told again whatever that was.
    told: Option<PaneReport>,
    /// Whether the user is looking at the terminal, which one that does not report its focus is
    /// taken to be.
    focused: bool,
}

impl<W: Write> Tui<W> {
    /// The TUI, not yet drawn: it is for the caller to set the terminal's background first.
    /// `cell` is the pixel size of a cell, when the terminal says it.
    fn start(
        out: W,
        size: Size,
        core: &Core,
        options: &Options,
        backdrop: Option<Backdrop>,
        cell: Option<(u16, u16)>,
    ) -> Self {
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
        let mut graphics = Graphics::new(options.graphics);
        graphics.set_cell(cell);
        for warning in core.warnings() {
            app.warn(warning);
        }
        Self {
            app,
            canvas: Canvas::new(out, size, options.theme.clone(), graphics),
            view: View::default(),
            staged: None,
            backdrop,
            reported: None,
            multiplexer: options.multiplexer.clone(),
            told: None,
            focused: true,
        }
    }

    /// Applies an input from `terminal`, and returns what the user asked for that the TUI cannot
    /// do itself.
    fn input(&mut self, input: Input, terminal: &impl Terminal) -> Option<Action> {
        let width = usize::from(self.canvas.size().width);
        match input {
            Input::Key(key) => self.app.on_key(key, width),
            Input::Paste(text) => {
                self.app.on_paste(&text);
                None
            }
            Input::Resize(width, height) => {
                self.canvas.resize(Size { width, height });
                self.canvas.graphics().set_cell(terminal.cell_pixels());
                None
            }
            Input::Mouse(mouse) => self.mouse(mouse),
            // The terminal may have dropped images while it showed something else: a tmux window
            // that was hidden, or a client that was detached.
            Input::FocusGained => {
                self.focused = true;
                self.canvas.graphics().forget_sent();
                None
            }
            Input::FocusLost => {
                self.focused = false;
                None
            }
        }
    }

    /// The mouse scrolls the conversation, selects in it and presses its copy buttons; what it
    /// selects, or a button holds, is to be copied.
    fn mouse(&mut self, mouse: MouseEvent) -> Option<Action> {
        let layout = Self::layout(&mut self.app, &mut self.canvas);
        self.view
            .mouse(mouse, &layout, Instant::now())
            .map(Action::Copy)
    }

    /// What is to be on the screen of `canvas` now: the conversation, and the dock below it.
    fn layout<'a>(app: &'a mut App, canvas: &mut Canvas<W>) -> Layout<'a> {
        let size = canvas.size();
        let (width, height) = (usize::from(size.width), usize::from(size.height));
        let dock = app.dock(width, height);
        // The scrollbar has a column of its own.
        let wrapped = width.saturating_sub(1);
        app.fit_transcript(wrapped, canvas.graphics());
        Layout::new(size, app.document(wrapped, canvas.graphics()), dock)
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

    /// Takes in what `happened` in the background, and returns what that asks for next, if
    /// anything.
    pub(crate) fn happened(
        &mut self,
        core: &Core,
        terminal: &mut impl Terminal,
        happened: Happened,
    ) -> Option<Action> {
        match happened {
            Happened::Run(event) => self.event(core, event),
            Happened::Ui(event) => self.on_ui(terminal, event),
            Happened::Pasted(picture) => {
                if let Some(picture) = picture {
                    self.app.attach_image(picture);
                }
            }
            Happened::Completed { wanted, answers } => self.app.completed(&wanted, answers),
            Happened::Finished { finished, said } => {
                for event in said {
                    self.on_ui(terminal, event);
                }
                return self.finished(core, finished);
            }
        }
        None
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

    /// What `/keymap` shows, from the keymap as it is now.
    fn keymap_page(&self, core: &Core, options: &Options) -> Vec<Line> {
        self.app
            .keymap_page(options.keybinds_path.as_deref(), &core.models())
    }

    /// Shows `lines` in the pager, with the terminal's background given back, and draws the
    /// screen again after.
    async fn page<T: Terminal>(
        &mut self,
        terminal: &mut Console<T>,
        lines: &[Line],
    ) -> io::Result<()> {
        self.restore_background(terminal)?;
        let theme = self.canvas.theme();
        let text: Vec<String> = lines
            .iter()
            .map(|line| match &line.figure {
                Some(Figure::Image(picture)) => image::placeholder(picture, line).to_ansi(theme),
                Some(Figure::Table(_)) | None => line.to_ansi(theme),
            })
            .collect();
        if let Err(error) = terminal.page(&text.join("\n")).await {
            self.app.warn(&format!("could not open the pager: {error}"));
        }
        // The pager can be stopped, which leaves the shell at its prompt.
        self.shell_had_the_terminal();
        self.retake_background(terminal).await?;
        self.canvas.forget();
        self.present()
    }

    /// Draws the screen as it is now, and tells the terminal what velox is doing.
    pub(crate) fn present(&mut self) -> io::Result<()> {
        self.report_status()?;
        let layout = Self::layout(&mut self.app, &mut self.canvas);
        let frame = self.view.compose(&layout);
        self.canvas.present(&frame)
    }

    /// Tells the terminal what velox is doing, when that changed. The bell rings as well when
    /// the change is one to come back for and the user is looking elsewhere.
    fn report_status(&mut self) -> io::Result<()> {
        let status = self.app.program_status();
        if self.reported.replace(status) == Some(status) {
            return Ok(());
        }
        let mut report = status.report();
        if status.calls_the_user() && !self.focused {
            report.push(program_status::BELL);
        }
        self.canvas.write_raw(report.as_bytes())
    }

    /// Tells the multiplexer what velox is doing and which Session is open, when either changed.
    pub(crate) async fn report_to_multiplexer(&mut self, core: &Core) {
        let Some(multiplexer) = &self.multiplexer else {
            return;
        };
        let report = PaneReport {
            state: self.app.program_status().into(),
            session: core.session_path().await,
        };
        if self.told.as_ref() != Some(&report) {
            multiplexer.report(&report);
            self.told = Some(report);
        }
    }

    /// The shell had the terminal, or may have: a multiplexer that saw its prompt takes velox to
    /// be gone, so the next report is made even when nothing changed.
    pub(crate) fn shell_had_the_terminal(&mut self) {
        self.told = None;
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

    /// Does what the user asked for with `action`, and says whether the TUI goes on.
    async fn act<T: Terminal>(
        &mut self,
        core: &Core,
        terminal: &mut Console<T>,
        options: &Options,
        background: &mut Background<'_>,
        action: Action,
    ) -> io::Result<Flow> {
        match action {
            Action::Quit => return Ok(Flow::Quit),
            Action::Scroll(way) => {
                let layout = Self::layout(&mut self.app, &mut self.canvas);
                self.view.scroll_half_page(way, &layout);
            }
            Action::Copy(text) => self.canvas.copy(&text)?,
            Action::Page(lines) => self.page(terminal, &lines).await?,
            Action::ShowKeymap => {
                let page = self.keymap_page(core, options);
                self.page(terminal, &page).await?;
            }
            Action::EditDraft(draft) => {
                // Boxed to keep the future of the whole loop small.
                Box::pin(self.edit_draft(core, terminal, options, background, &draft)).await?;
            }
            Action::Submit(message) => {
                self.view.follow();
                match core.submit(self.submission(message)) {
                    Ok(started) => background.follow(started),
                    Err(error) => self.submit_failed(&error.to_string()),
                }
            }
            // A steer that finds the run over stays queued, and returns to the editor with the
            // rest when the run's end is shown.
            Action::Steer(message) => {
                self.view.follow();
                if let Err(SteerError::Skill(error)) =
                    core.steer(self.submission(message.clone())).await
                {
                    self.app.steer_refused(message, &error.to_string());
                }
            }
            Action::AttachImage => background.pasting.start(&options.clipboard),
            Action::Abort => core.abort(),
            Action::Amend { index, message } => {
                if let Some(started) = self.amend(core, index, message).await? {
                    background.follow(started);
                }
            }
            action @ (Action::Command { .. }
            | Action::CancelCommand
            | Action::OpenModels
            | Action::OpenThinking
            | Action::OpenSessions
            | Action::OpenLogin
            | Action::OpenLogout
            | Action::Login { .. }
            | Action::Logout(_)
            | Action::Enable(_)
            | Action::NewSession
            | Action::Reload
            | Action::OpenTheme
            | Action::SetTheme(_)
            | Action::SetModel { .. }
            | Action::SetThinking(_)
            | Action::CycleModel(_)
            | Action::CycleThinking
            | Action::ToggleFavourite(_)
            | Action::Resume(_)
            | Action::OpenAmend) => {
                self.carry_out(core, terminal, options, &mut background.commands, action)
                    .await?;
            }
        }
        Ok(Flow::Go)
    }

    /// Saves the draft to `store`, and says whether it could: a failure is shown as a warning,
    /// and tried again later.
    async fn save_draft(&mut self, store: &mut DraftStore, core: &Core) -> bool {
        let Err(error) = store.flush(core).await else {
            return true;
        };
        self.app.warn(&format!("could not save draft: {error}"));
        store.retry_later();
        false
    }

    /// The process was asked to stop: gives the terminal and its background to the shell, stops,
    /// and takes them back when it is continued.
    async fn suspend<T: Terminal>(&mut self, terminal: &mut Console<T>) -> io::Result<()> {
        self.restore_background(terminal)?;
        terminal.hand_off()?;
        terminal.stop().await?;
        self.reacquire(terminal).await
    }

    /// The terminal is the TUI's again after something else had it, and what is on it is not to
    /// be trusted: takes it back and draws everything again.
    async fn reacquire<T: Terminal>(&mut self, terminal: &mut Console<T>) -> io::Result<()> {
        let size = terminal.take_back()?;
        self.retake_background(terminal).await?;
        self.canvas.resize(size);
        self.canvas.graphics().set_cell(terminal.cell_pixels());
        self.shell_had_the_terminal();
        self.present()
    }

    /// Gives the terminal and its background back to the shell, which has its own screen as it
    /// was, and leaves the conversation on it: the alternate screen it was on is gone. So is
    /// the terminal's record of what velox was doing.
    fn finish(mut self, terminal: &mut impl Terminal) -> io::Result<()> {
        self.canvas.delete_images()?;
        self.canvas.write_raw(program_status::CLEAR)?;
        self.restore_background(terminal)?;
        terminal.release()?;
        self.canvas.print(self.app.transcript())
    }
}

/// Runs the interactive Front-end on the terminal until the user quits.
///
/// # Errors
///
/// Returns the error when the terminal cannot be set up, read or written.
pub async fn run(core: &Core, options: Options) -> io::Result<()> {
    let raw_mode = terminal::RawMode::enter_fullscreen()?;
    let (width, height) = crossterm::terminal::size()?;
    let result = run_with(
        core,
        options,
        Size { width, height },
        StdTerminal::for_tui()?,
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
    terminal: T,
    out: W,
) -> io::Result<()>
where
    T: Terminal,
    W: Write,
{
    let multiplexer = options.multiplexer.clone();
    let result = run_until_quit(core, options, size, terminal, out).await;
    // However it ended, and once the shell has its screen back, which is not to wait for this.
    if let Some(multiplexer) = multiplexer {
        multiplexer.release();
    }
    result
}

/// The TUI from its first frame until the user quits and the shell has the terminal back.
async fn run_until_quit<T, W>(
    core: &Core,
    mut options: Options,
    size: Size,
    terminal: T,
    mut out: W,
) -> io::Result<()>
where
    T: Terminal,
    W: Write,
{
    let mut terminal = Console::new(terminal);
    let original = terminal.background(&mut out).await?;
    options.theme = options.theme.for_tone(Rgb::tone_of(original));
    let backdrop = terminal.background_wait().map(|_| Backdrop::new(original));
    let cell = terminal.cell_pixels();
    let mut tui = Tui::start(out, size, core, &options, backdrop, cell);
    let mut drafts = open_draft(core, &mut tui.app).await;
    tui.show_background(&mut terminal)?;
    tui.present()?;
    let mut background = Background::new(core);
    let mut spinner = interval(SPINNER_INTERVAL);
    spinner.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tui.report_to_multiplexer(core).await;
        tokio::select! {
            heard = terminal.hear() => {
                let Some(heard) = heard else { break };
                let next = match heard? {
                    Heard::Input(next) => next,
                    Heard::Stop => {
                        tui.suspend(&mut terminal).await?;
                        continue;
                    }
                    Heard::Signal(Signal::Continue) => {
                        tui.reacquire(&mut terminal).await?;
                        continue;
                    }
                    Heard::Signal(Signal::Terminate) => break,
                };
                let action = tui.input(next, &terminal);
                if let Some(store) = &mut drafts {
                    store.observe(tui.app.draft());
                    if matches!(action, Some(Action::EditDraft(_))) {
                        tui.save_draft(store, core).await;
                    }
                    if matches!(action, Some(Action::NewSession | Action::Resume(_)))
                        && let Err(error) = store.flush(core).await
                    {
                        tui.app.warn(&format!("could not save draft; session not changed: {error}"));
                        store.retry_later();
                        tui.present()?;
                        continue;
                    }
                }
                let old_path = core.session_path().await;
                if let Some(action) = action
                    && let Flow::Quit = tui
                        .act(core, &mut terminal, &options, &mut background, action)
                        .await?
                {
                    break;
                }
                if core.session_path().await != old_path {
                    drafts = open_draft(core, &mut tui.app).await;
                }
                background.completing.want(tui.app.wanted_completion());
                tui.present()?;
            }
            happened = background.next() => {
                if let Some(next) = tui.happened(core, &mut terminal, happened) {
                    tui.carry_out(core, &mut terminal, &options, &mut background.commands, next).await?;
                }
                tui.present()?;
            }
            () = async { tokio::time::sleep_until(drafts.as_ref().and_then(DraftStore::deadline).unwrap_or_else(tokio::time::Instant::now)).await }, if drafts.as_ref().and_then(DraftStore::deadline).is_some() => {
                if let Some(store) = &mut drafts
                    && !tui.save_draft(store, core).await
                {
                    tui.present()?;
                }
            }
            _ = spinner.tick(), if tui.app.needs_spinner() => {
                tui.tick();
                tui.present()?;
            }
        }
        if let Some(store) = &mut drafts {
            store.observe(tui.app.draft());
            if !store.draft().is_empty() && tui.app.draft().is_empty() {
                tui.save_draft(store, core).await;
            }
        }
    }
    if let Some(store) = &mut drafts {
        store.observe(tui.app.draft());
        tui.save_draft(store, core).await;
    }
    tui.finish(&mut terminal)
}

async fn open_draft(core: &Core, app: &mut App) -> Option<DraftStore> {
    match DraftStore::open(core).await {
        Ok(store) => {
            app.restore_draft(store.draft().clone());
            Some(store)
        }
        Err(error) => {
            app.warn(&format!("could not restore draft: {error}"));
            None
        }
    }
}
