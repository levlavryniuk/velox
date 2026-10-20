//! The author-facing `Command` trait and its error type.

use std::error::Error;
use std::fmt;
use std::future::Future;

use velox_plugin::CommandCx;
use velox_protocol::Completion;

/// A command a plugin offers the user, typed as `/name arguments`.
///
/// A command runs as soon as the user asks, even while the agent is working. It returns
/// [`CommandError`] for a failure the user should see; success is silent. A command that must
/// stop early when the user gives up on it watches `cx.cancel()`.
///
/// The Core reserves some names for itself (`amend`, `login`, `logout`, `model`, `new`,
/// `reload`, `resume`, `quit` and `thinking`); a plugin that declares one is refused at the
/// handshake, with the rest of the plugin kept.
pub trait Command: Send + Sync + 'static {
    /// What the user types after the slash.
    const NAME: &'static str;

    /// What the command does, shown next to its name in completion.
    const DESCRIPTION: &'static str;

    /// Whether [`complete`](Self::complete) offers anything. Set it when you implement it: the
    /// Core only asks a command that says so.
    const COMPLETES: bool = false;

    /// Runs the command. `args` is what the user typed after the name, trimmed.
    fn run(
        &self,
        args: &str,
        cx: &CommandCx,
    ) -> impl Future<Output = Result<(), CommandError>> + Send;

    /// The ways to finish `prefix`, what the user has typed after the name so far. The Core asks
    /// as the user types, drops answers that arrive late and gives up after a short time, so
    /// answer quickly or stop on `cx.cancel()`.
    fn complete(
        &self,
        prefix: &str,
        cx: &CommandCx,
    ) -> impl Future<Output = Vec<Completion>> + Send {
        let _ = (prefix, cx);
        std::future::ready(Vec::new())
    }
}

/// A command that failed; the user sees the message.
///
/// Any [`std::error::Error`] converts into one, so `?` works. The conversion keeps only the
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    message: String,
}

impl CommandError {
    /// An error with the given message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// What the user will read.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

// Like `ToolError`, this does not implement `Error`, or the blanket impl would overlap with the
// reflexive `From<T> for T`.
impl<E: Error> From<E> for CommandError {
    fn from(error: E) -> Self {
        Self::new(error.to_string())
    }
}
