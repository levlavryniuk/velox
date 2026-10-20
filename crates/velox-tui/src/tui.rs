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
use velox_core::{Core, Event, Events, ToolDisplay};
use velox_protocol::Message;

use crate::app::{Action, App};
use crate::footer::Footer;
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
}

/// What the TUI needs of the terminal besides drawing on it: what the user does, and a way to
/// hand the terminal to a pager.
pub trait Terminal: Stream<Item = io::Result<Input>> + Unpin {
    /// Shows `text` in a pager, which has the terminal until it exits. `text` carries ANSI
    /// styling and has no line wrapping of its own.
    fn page(&mut self, text: &str) -> impl Future<Output = io::Result<()>>;
}

/// The app and the screen it draws on.
struct Tui<W> {
    app: App,
    screen: Screen<W>,
}

impl<W: Write> Tui<W> {
    fn start(out: W, size: Size, core: &Core, options: &Options) -> io::Result<Self> {
        let footer = Footer::new(
            &options.cwd,
            options.home.as_deref(),
            &core.model_ref(),
            core.model(),
        );
        let mut tui = Self {
            app: App::new(footer, &options.history, &options.displays, core.warnings()),
            screen: Screen::new(out, size),
        };
        tui.present()?;
        Ok(tui)
    }

    /// Applies an input. `false` for a redraw means one is deferred: a resize is debounced,
    /// because the terminal repaints what it holds as it re-wraps, and drawing before it has
    /// finished paints from an anchor that no longer exists.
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

    fn event(&mut self, event: Event) {
        self.app.on_event(event);
    }

    fn tick(&mut self) {
        self.app.tick();
    }

    fn submit_failed(&mut self, reason: &str) {
        self.app.submit_failed(reason);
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

    /// Writes what is new into scrollback and brings the live area up to date.
    fn present(&mut self) -> io::Result<()> {
        let commits = self.app.take_commits();
        let width = usize::from(self.screen.size().width);
        self.screen.present(&commits, &self.app.live(width))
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
                        Some(Action::Submit(text)) => match core.submit(text) {
                            Ok(started) => events = Some(started),
                            Err(error) => tui.submit_failed(&error.to_string()),
                        },
                        // A steer that finds the run over stays queued, and returns to the
                        // editor with the rest when the run's end is shown.
                        Some(Action::Steer(text)) => {
                            core.steer(text).ok();
                        }
                        Some(Action::Abort) => core.abort(),
                        None => {}
                    }
                    if resize_due.is_none() {
                        tui.present()?;
                    }
                }
            }
            next = next_event(&mut events) => match next {
                Some(event) => {
                    tui.event(event);
                    if redraw {
                        tui.present()?;
                    }
                }
                None => events = None,
            },
            _ = spinner.tick(), if tui.app.is_running() => {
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
