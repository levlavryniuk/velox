//! Hooks: the points where a plugin intercepts the Core's work.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core_call::PluginEntry;
use crate::message::Message;
use crate::tool::{ToolCall, ToolResult};

/// A hook a plugin can subscribe to in its [`Manifest`](crate::Manifest).
///
/// The Core only calls a hook on the plugins that subscribed to it. Hooks run as a chain in
/// config order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Hook {
    /// Contributes [`PromptSection`]s to the system prompt, at the start of every run.
    SystemPrompt,
    /// Sees the user's input, source-tagged, before it becomes a message: may rewrite or consume
    /// it. Method `input`.
    Input,
    /// Rewrites the messages sent for one provider request; the session keeps the originals.
    /// Method `context`.
    Context,
    /// Sees a tool call after the Core validated it, before it runs: may rewrite its arguments
    /// or block it. A hook that fails or times out blocks the call. Method `tool_call`.
    ToolCall,
    /// Sees a tool's result before the model does: may replace it. Method `tool_result`.
    ToolResult,
    /// Sees what an amend discarded, after the Core cut the session and before the run starts
    /// again from the edit; cannot veto it. Method `amend`.
    Amend,
}

impl Hook {
    /// The hook's name as the protocol writes it, which is also what `vx plugin` shows.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::SystemPrompt => "system_prompt",
            Self::Input => "input",
            Self::Context => "context",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::Amend => "amend",
        }
    }
}

/// Where a piece of [`Input`] came from, which lets a hook ignore what it did not mean to catch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    /// The user typed it.
    User,
    /// A plugin command produced it.
    Command,
    /// A plugin sent it as a message.
    Plugin,
}

/// Params of the `input` hook: text on its way to becoming a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Input {
    /// The text, after a `/skill-name` was expanded.
    pub text: String,
    /// Who produced it.
    pub source: InputSource,
}

impl Input {
    /// Text the user typed.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            source: InputSource::User,
        }
    }
}

/// What the `input` hook decides about the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum InputAction {
    /// Go on with this text, which may be the one the hook was given or a rewrite of it. The
    /// next plugin in the chain sees it.
    Continue {
        /// The text to go on with.
        text: String,
    },
    /// The hook handled the input itself: no message is made and no later plugin sees it.
    Consume,
}

/// Params of the `context` hook: the messages of one provider request. The answer is the
/// messages to send instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextParams {
    /// The conversation as the next request would carry it.
    pub messages: Vec<Message>,
}

/// What the `tool_call` hook decides about a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ToolCallAction {
    /// Let the call run with these arguments, which may be the ones it came with or a rewrite.
    /// The Core validates a rewrite again, and the next plugin in the chain sees it.
    Continue {
        /// The arguments to run the call with.
        args: serde_json::Value,
    },
    /// Do not run the call: the model gets `reason` as an error result, and no later plugin
    /// sees the call.
    Block {
        /// Why, written for the model.
        reason: String,
    },
}

/// Params of the `tool_result` hook: a finished call and what it returned. The answer is the
/// result to give the model instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolResultParams {
    /// The call, with the arguments it ran with.
    pub call: ToolCall,
    /// What it returned.
    pub result: ToolResult,
}

/// Params of the `amend` hook: what the user's amend discarded from the session. The answer is
/// `null`; a plugin that has something to say about it tells the user itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AmendParams {
    /// The messages that were discarded, oldest first: the amended message and everything after.
    pub discarded_messages: Vec<Message>,
    /// The plugin's own entries that were discarded, oldest first. Other plugins' are not
    /// shown.
    pub discarded_entries: Vec<PluginEntry>,
}

/// A piece of the system prompt, contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PromptSection {
    /// Names the section, for diagnostics.
    pub id: String,
    /// The text the model reads.
    pub text: String,
}

impl PromptSection {
    /// A section with the given id and text.
    #[must_use]
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }
}
