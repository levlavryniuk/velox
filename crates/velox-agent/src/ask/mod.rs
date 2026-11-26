//! Asking the user questions, whichever command needs answers: the dialogs of the terminal, the
//! config a plugin's schema asks for, and what stops it.
//!
//! The flows that ask (the setup wizard, `vx plugin add`) are written against [`Interface`], so
//! a test can play the user; the terminal is one implementation of it.

pub(crate) mod schema;
#[cfg(test)]
pub(crate) mod script;

use std::io::{self, IsTerminal, Write};

use velox_engine::{Cancel, ModelChoice, Selection, Ui};
use velox_protocol::{Answer, Dialog};
use velox_terminal_ui::{BundledTheme, Prompter, Terminal, Theme};

/// Whether there is a person to ask: stdin and stdout are a terminal.
pub(crate) fn on_a_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// How a flow talks to the user.
pub(crate) trait Interface {
    /// Puts `dialog` to the user; `None` when they give up.
    async fn ask(&mut self, dialog: &Dialog) -> io::Result<Option<Answer>>;

    /// Has the user choose among `choices`, and the thinking level for the model they pick,
    /// starting from `current`; `None` when they give up.
    async fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        current: Option<Selection>,
    ) -> io::Result<Option<Selection>>;

    /// Has the user choose a bundled theme, with the one `current` is built on first and every
    /// theme shown with `current`'s overrides; `None` when they give up. Saving it is for the
    /// caller.
    async fn choose_theme(&mut self, current: &Theme) -> io::Result<Option<&'static BundledTheme>>;

    /// Runs `work` while the user is shown and asked what the plugins it talks to send on `ui`;
    /// the user ending it early cancels `cancel`.
    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R>;

    /// Tells the user something.
    fn note(&mut self, text: &str) -> io::Result<()>;

    /// Whether there is a person to ask. A flow that cannot do without one stops early when
    /// there is none.
    fn attended(&self) -> bool {
        true
    }
}

/// Why a flow that asks ended without finishing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The user gave up.
    Cancelled,
    /// Something is wrong that the user has to fix first.
    Failed(String),
}

impl Stop {
    /// A failure for the user to fix, saying `cause`.
    pub(crate) fn failed(cause: impl std::fmt::Display) -> Self {
        Self::Failed(cause.to_string())
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Failed(format!("the terminal failed: {error}"))
    }
}

impl<T: Terminal, W: Write> Interface for Prompter<T, W> {
    async fn ask(&mut self, dialog: &Dialog) -> io::Result<Option<Answer>> {
        Prompter::ask(self, dialog).await
    }

    async fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        current: Option<Selection>,
    ) -> io::Result<Option<Selection>> {
        Prompter::choose_model(self, choices, current).await
    }

    async fn choose_theme(&mut self, current: &Theme) -> io::Result<Option<&'static BundledTheme>> {
        Prompter::choose_theme(self, current).await
    }

    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        Prompter::serve(self, ui, cancel, work).await
    }

    fn note(&mut self, text: &str) -> io::Result<()> {
        Prompter::note(self, text)
    }
}

/// The index of the option the user chose.
pub(crate) async fn select(
    interface: &mut impl Interface,
    title: &str,
    options: Vec<String>,
) -> Result<usize, Stop> {
    let dialog = Dialog::Select {
        title: title.to_owned(),
        options,
    };
    match interface.ask(&dialog).await? {
        Some(Answer::Select { index }) => Ok(index),
        Some(
            Answer::Confirm { .. }
            | Answer::Input { .. }
            | Answer::Secret { .. }
            | Answer::Questionnaire(_),
        )
        | None => Err(Stop::Cancelled),
    }
}

/// Whether the user said yes.
pub(crate) async fn confirm(interface: &mut impl Interface, title: &str) -> Result<bool, Stop> {
    let dialog = Dialog::Confirm {
        title: title.to_owned(),
        message: None,
    };
    match interface.ask(&dialog).await? {
        Some(Answer::Confirm { confirmed }) => Ok(confirmed),
        Some(
            Answer::Select { .. }
            | Answer::Input { .. }
            | Answer::Secret { .. }
            | Answer::Questionnaire(_),
        )
        | None => Err(Stop::Cancelled),
    }
}

/// What the user typed.
pub(crate) async fn text(
    interface: &mut impl Interface,
    title: &str,
    placeholder: Option<String>,
) -> Result<String, Stop> {
    let dialog = Dialog::Input {
        title: title.to_owned(),
        placeholder,
    };
    match interface.ask(&dialog).await? {
        Some(Answer::Input { text }) => Ok(text),
        Some(
            Answer::Select { .. }
            | Answer::Confirm { .. }
            | Answer::Secret { .. }
            | Answer::Questionnaire(_),
        )
        | None => Err(Stop::Cancelled),
    }
}
