//! Work the TUI waits on while it keeps drawing and reading keys: the arguments a plugin is asked
//! to complete as the user types, and a plugin command that is running.

use std::pin::Pin;
use std::time::Duration;

use tokio::time::{Instant, sleep_until};
use velox_core::{Cancel, CommandError, Core};
use velox_protocol::Completion;

use crate::completion::Wanted;

/// How long typing must pause before a plugin is asked to complete; a keystroke inside it
/// restarts the wait, so a plugin is not asked about every character.
const DEBOUNCE: Duration = Duration::from_millis(120);

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// A plugin being asked to complete some arguments.
struct Asking<'a> {
    wanted: Wanted,
    cancel: Cancel,
    answer: Boxed<'a, Vec<Completion>>,
}

/// Asks plugins to complete arguments, once typing pauses and for the latest text only.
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
    /// anything else drops the plugin's answer to the old question, telling it to stop, and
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
        let core = self.core;
        let (command, prefix, token) = (
            wanted.command.clone(),
            wanted.prefix.clone(),
            cancel.clone(),
        );
        self.asking = Some(Asking {
            wanted,
            cancel,
            answer: Box::pin(async move { core.complete(&command, &prefix, &token).await }),
        });
    }
}

/// A plugin command that is running.
struct Running<'a> {
    cancel: Cancel,
    result: Boxed<'a, Result<(), CommandError>>,
}

/// Runs plugin commands one at a time.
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

    /// Starts `name` with `args`. Returns `false`, and starts nothing, while a command is
    /// already running.
    pub(crate) fn start(&mut self, name: String, args: String) -> bool {
        if self.running.is_some() {
            return false;
        }
        let cancel = Cancel::new();
        let (core, token) = (self.core, cancel.clone());
        self.running = Some(Running {
            cancel,
            result: Box::pin(async move { core.run_command(&name, &args, &token).await }),
        });
        true
    }

    /// Tells the running command to stop; it still gets to finish.
    pub(crate) fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
    }

    /// How the running command ended. Waits for ever when none is running.
    pub(crate) async fn finished(&mut self) -> Result<(), CommandError> {
        let Some(running) = &mut self.running else {
            return std::future::pending().await;
        };
        let result = running.result.as_mut().await;
        self.running = None;
        result
    }
}
