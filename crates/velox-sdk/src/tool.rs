//! The author-facing `Tool` trait and its error type.

use std::error::Error;
use std::fmt;
use std::future::Future;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use velox_plugin::ToolCx;
use velox_protocol::{DialogKind, ExecutionMode, StyledLine, ToolOutput, ToolResult, Usage};

/// An action a plugin offers the model.
///
/// Authors write `async fn call`; the `Send` bound on its future is what the Core needs to run
/// calls concurrently. Return [`ToolError`] for a failure the model should see and may recover
/// from: the Core flattens it into an error result, so authors never handle the wire flag. A
/// call has no timeout and must stop when `cx.cancel()` fires.
pub trait Tool: Send + Sync + 'static {
    /// The name the model calls the tool by.
    const NAME: &'static str;

    /// What the tool does and when to use it, written for the model.
    const DESCRIPTION: &'static str;

    /// How calls are scheduled within one assistant message. [`Parallel`] unless a tool's calls
    /// must not overlap.
    ///
    /// [`Parallel`]: ExecutionMode::Parallel
    const MODE: ExecutionMode = ExecutionMode::Parallel;

    /// The kinds of dialog a call may open, for a tool that needs someone to answer. The Core
    /// offers the tool to the model only on turns where the Front-end draws all of them, so a
    /// tool that asks the user is never offered where nobody can answer.
    const ASKS: &'static [DialogKind] = &[];

    /// The arguments. Their JSON Schema is what the model sees and what the Core validates a
    /// call against, so a call reaching [`call`](Self::call) is already well-formed.
    type Args: DeserializeOwned + JsonSchema + Send;

    /// Runs one call. `args` has already passed validation against the schema of [`Self::Args`].
    fn call(
        &self,
        args: Self::Args,
        cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send;

    /// The header of a call as the user sees it, such as `read src/main.rs`. `None` leaves the
    /// Front-end to show the tool's name and its arguments.
    ///
    /// Pure: it runs wherever the call is shown, including when a session is resumed, and must
    /// not touch the outside world.
    fn display_call(&self, args: &Self::Args) -> Option<Vec<StyledLine>> {
        let _ = args;
        None
    }

    /// The body of a result as the user sees it. `result` is what the call produced so far when
    /// `partial` is true, and its final result otherwise. `None` leaves the Front-end to show
    /// the result's text.
    ///
    /// The Front-end shortens long output to a preview and offers the whole in a pager, so
    /// return every line. Pure, like [`display_call`](Self::display_call).
    fn display_result(
        &self,
        args: &Self::Args,
        result: &ToolResult,
        partial: bool,
    ) -> Option<Vec<StyledLine>> {
        let _ = (args, result, partial);
        None
    }
}

/// A tool call that failed; the model sees the message and may try something else.
///
/// Any [`std::error::Error`] converts into one, so `?` works. The conversion keeps only the
/// message, so wrap errors that need context with [`ToolError::new`] and `format!`. A failure
/// can still carry details for its display and the usage of the models it called, as a
/// [`ToolOutput`] does.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolError {
    message: String,
    details: serde_json::Value,
    // Boxed: most errors have none, and every `Result` that holds one would pay for it.
    usage: Option<Box<Usage>>,
}

impl ToolError {
    /// An error with the given message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            details: serde_json::Value::Null,
            usage: None,
        }
    }

    /// Sets the structured details that renderers and plugins see; the model never does.
    #[must_use]
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = details;
        self
    }

    /// Sets what the models the call used cost before it failed; the model never sees it.
    #[must_use]
    pub fn with_usage(mut self, usage: Usage) -> Self {
        self.usage = Some(Box::new(usage));
        self
    }

    /// What the model will read.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<ToolError> for ToolResult {
    fn from(error: ToolError) -> Self {
        Self {
            details: error.details,
            usage: error.usage.map(|usage| *usage),
            ..Self::error(error.message)
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

// `ToolError` deliberately does not implement `Error`: that would make this blanket impl overlap
// with the reflexive `From<T> for T`.
impl<E: Error> From<E> for ToolError {
    fn from(error: E) -> Self {
        Self::new(error.to_string())
    }
}
