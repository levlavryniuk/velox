//! Work the TUI waits on while it keeps drawing and reading keys: the arguments a plugin is asked
//! to complete and the paths looked for as the user types, and a plugin command or a login that
//! is running.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::{Instant, sleep_until, timeout_at};
use velox_engine::{AuthError, Cancel, CommandError, Core, Event, Events, Preset, Ui, UiEvent};
use velox_picture::Picture;
use velox_protocol::{AuthMethod, Completion};

use crate::clipboard::Clipboard;
use crate::completion::Wanted;
use crate::enable::{self, EnableError, Enabled};
use crate::plugin_dialog::DIALOG_KINDS;

/// How long typing must pause before completions are looked for; a keystroke inside it restarts
/// the wait, so a plugin is not asked about every character, nor the disk searched for each.
const DEBOUNCE: Duration = Duration::from_millis(120);

/// How long the clipboard has to answer before it is given up on: its owner may be gone or hung.
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(2);

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Completions being looked for.
struct Asking<'a> {
    wanted: Wanted,
    cancel: Cancel,
    answer: Boxed<'a, Vec<Completion>>,
}

/// Looks for completions, once typing pauses and for the latest text only.
pub(crate) struct Completing<'a> {
    core: &'a Core,
    wanted: Option<Wanted>,
    /// When to ask for `wanted`; `None` once it has been asked.
    due: Option<Instant>,
    asking: Option<Asking<'a>>,
}

impl<'a> Completing<'a> {
    pub(crate) fn new(core: &'a Core) -> Self {
        Self {
            core,
            wanted: None,
            due: None,
            asking: None,
        }
    }

    /// Wants `wanted` completed, or nothing. Asking for what is already wanted changes nothing;
    /// anything else drops the answer to the old question, telling whoever finds it to stop, and
    /// waits for typing to pause.
    pub(crate) fn want(&mut self, wanted: Option<&Wanted>) {
        if self.wanted.as_ref() == wanted {
            return;
        }
        if let Some(asking) = self.asking.take() {
            asking.cancel.cancel();
        }
        self.wanted = wanted.cloned();
        self.due = wanted.map(|_| Instant::now() + DEBOUNCE);
    }

    /// The next answer, with what it answers. Waits for ever when nothing is wanted.
    pub(crate) async fn next(&mut self) -> (Wanted, Vec<Completion>) {
        loop {
            if let Some(asking) = &mut self.asking {
                let answers = asking.answer.as_mut().await;
                let wanted = asking.wanted.clone();
                self.asking = None;
                return (wanted, answers);
            }
            match self.due {
                Some(at) => {
                    sleep_until(at).await;
                    self.due = None;
                    self.ask();
                }
                None => std::future::pending().await,
            }
        }
    }

    fn ask(&mut self) {
        let Some(wanted) = self.wanted.clone() else {
            return;
        };
        let cancel = Cancel::new();
        let answer: Boxed<'a, Vec<Completion>> = match wanted.clone() {
            Wanted::Arguments { command, prefix } => {
                let (core, token) = (self.core, cancel.clone());
                Box::pin(async move { core.complete(&command, &prefix, &token).await })
            }
            Wanted::Path { search, .. } => {
                let token = cancel.clone();
                Box::pin(async move {
                    let found = tokio::task::spawn_blocking(move || search.run(&token)).await;
                    found
                        .unwrap_or_default()
                        .into_iter()
                        .map(Completion::new)
                        .collect()
                })
            }
        };
        self.asking = Some(Asking {
            wanted,
            cancel,
            answer,
        });
    }
}

/// How a plugin command or a login ended.
pub(crate) enum Finished {
    Command(Result<(), CommandError>),
    Login {
        provider: String,
        result: Result<(), AuthError>,
    },
    /// A provider was set up from a preset.
    Enabled {
        label: &'static str,
        result: Result<Enabled, EnableError>,
    },
}

/// A plugin command or a login that is running.
struct Running<'a> {
    cancel: Cancel,
    result: Boxed<'a, Finished>,
}

/// Runs plugin commands and logins, one at a time: both talk to the user while they run, so
/// the TUI keeps reading keys and drawing meanwhile.
pub(crate) struct Commands<'a> {
    core: &'a Core,
    running: Option<Running<'a>>,
}

impl<'a> Commands<'a> {
    pub(crate) fn new(core: &'a Core) -> Self {
        Self {
            core,
            running: None,
        }
    }

    /// Starts `name` with `args`. Returns `false`, and starts nothing, while something is
    /// already running.
    pub(crate) fn start(&mut self, name: String, args: String) -> bool {
        self.begin(|core, cancel| {
            Box::pin(
                async move { Finished::Command(core.run_command(&name, &args, &cancel).await) },
            )
        })
    }

    /// Starts logging in to `provider` by `method`. Returns `false`, and starts nothing, while
    /// something is already running.
    pub(crate) fn start_login(&mut self, provider: String, method: AuthMethod) -> bool {
        self.begin(|core, cancel| {
            Box::pin(async move {
                let result = core.login(&provider, &method, &cancel).await;
                Finished::Login { provider, result }
            })
        })
    }

    /// Starts setting up the provider of `preset` in the config file at `path`. Returns `false`,
    /// and starts nothing, while something is already running.
    pub(crate) fn start_enable(&mut self, path: Option<PathBuf>, preset: Preset) -> bool {
        self.begin(|core, cancel| {
            Box::pin(async move {
                let result = tokio::select! {
                    result = enable::enable(core, path.as_deref(), &preset) => result,
                    () = cancel.cancelled() => Err(EnableError::GaveUp),
                };
                Finished::Enabled {
                    label: preset.label,
                    result,
                }
            })
        })
    }

    fn begin(&mut self, work: impl FnOnce(&'a Core, Cancel) -> Boxed<'a, Finished>) -> bool {
        if self.running.is_some() {
            return false;
        }
        let cancel = Cancel::new();
        self.running = Some(Running {
            result: work(self.core, cancel.clone()),
            cancel,
        });
        true
    }

    /// Tells what is running to stop; it still gets to finish.
    pub(crate) fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
    }

    /// How what is running ended. Waits for ever when nothing is.
    pub(crate) async fn finished(&mut self) -> Finished {
        let Some(running) = &mut self.running else {
            return std::future::pending().await;
        };
        let finished = running.result.as_mut().await;
        self.running = None;
        finished
    }
}

/// The clipboard being read for an image.
#[derive(Default)]
pub(crate) struct Pasting {
    read: Option<(oneshot::Receiver<Option<Picture>>, Instant)>,
}

impl Pasting {
    /// Starts reading an image from `clipboard`, on a thread of its own: a clipboard that never
    /// answers must not hold up the TUI, nor its exit. A read in progress is given up on.
    pub(crate) fn start(&mut self, clipboard: &Arc<dyn Clipboard>) {
        let (sender, receiver) = oneshot::channel();
        let clipboard = Arc::clone(clipboard);
        // A thread that cannot start drops the sender, which reads as an empty clipboard.
        std::thread::Builder::new()
            .name("clipboard".to_owned())
            .spawn(move || sender.send(clipboard.image()).ok())
            .ok();
        self.read = Some((receiver, Instant::now() + CLIPBOARD_TIMEOUT));
    }

    /// The image the read found, once it is over; `None` when there was none, the clipboard could
    /// not be read or it took too long. Waits for ever when nothing is being read.
    pub(crate) async fn next(&mut self) -> Option<Picture> {
        let Some((receiver, deadline)) = &mut self.read else {
            return std::future::pending().await;
        };
        let read = timeout_at(*deadline, receiver).await;
        self.read = None;
        read.ok()?.ok()?
    }
}

/// What happened that the TUI hears of apart from the keyboard and the clock.
pub(crate) enum Happened {
    /// The run in progress did something.
    Run(Event),
    /// A plugin showed or asked something.
    Ui(UiEvent),
    /// The completions of `wanted` were found.
    Completed {
        wanted: Wanted,
        answers: Vec<Completion>,
    },
    /// The clipboard was read for an image: `None` when it gave none.
    Pasted(Option<Picture>),
    /// A plugin command, login or setup ended, after `said` what it had left to say.
    Finished {
        finished: Finished,
        said: Vec<UiEvent>,
    },
}

/// Everything the TUI waits on besides the keyboard and the clock: the run, what plugins show
/// and ask, completions and the command or login in progress. One place to wait on them all, so
/// that whoever has the terminal for long, the editor of the user's choice among them, can keep
/// them going meanwhile.
pub(crate) struct Background<'a> {
    core: &'a Core,
    run: Option<Events>,
    ui: Ui,
    pub(crate) completing: Completing<'a>,
    pub(crate) commands: Commands<'a>,
    pub(crate) pasting: Pasting,
}

impl<'a> Background<'a> {
    pub(crate) fn new(core: &'a Core) -> Self {
        Self {
            core,
            run: None,
            ui: core.take_ui(&DIALOG_KINDS).unwrap_or_default(),
            completing: Completing::new(core),
            commands: Commands::new(core),
            pasting: Pasting::default(),
        }
    }

    /// Follows the events of `run`, which has started.
    pub(crate) fn follow(&mut self, run: Events) {
        self.run = Some(run);
    }

    /// What happens next. Waits for ever when nothing is going on.
    pub(crate) async fn next(&mut self) -> Happened {
        loop {
            tokio::select! {
                next = next_event(&mut self.run) => match next {
                    Some(event) => return Happened::Run(event),
                    None => self.run = None,
                },
                event = self.ui.next() => return Happened::Ui(event),
                // A run a plugin started; only one run exists, so it comes after the one shown
                // now.
                started = self.core.next_started_run(), if self.run.is_none() => {
                    self.run = Some(started);
                }
                (wanted, answers) = self.completing.next() => {
                    return Happened::Completed { wanted, answers };
                }
                picture = self.pasting.next() => return Happened::Pasted(picture),
                finished = self.commands.finished() => {
                    // What the command or login said before it ended is shown before how it
                    // ended.
                    let said = std::iter::from_fn(|| self.ui.try_next()).collect();
                    return Happened::Finished { finished, said };
                }
            }
        }
    }
}

/// The next event of the run in progress; never, when there is none.
async fn next_event(run: &mut Option<Events>) -> Option<Event> {
    match run {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}
