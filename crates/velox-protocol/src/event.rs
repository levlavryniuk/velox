//! Plugin events: what a plugin observes of a session without being able to change it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::message::Message;
use crate::tool::{ToolCall, ToolOutput, ToolResult};

/// Why a session started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionStartReason {
    /// velox started on a session with no messages.
    Startup,
    /// velox started on, or the user switched to, a session that already has messages.
    Resume,
    /// The user began a new session.
    New,
    /// The user amended a message: the session was cut back and a run starts from the edit.
    Amend,
    /// The plugins were loaded again; every plugin is told, as a plugin may be a new process.
    Reload,
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionEndReason {
    /// The user began a new session.
    New,
    /// The user switched to another session.
    Resume,
    /// The plugins are about to be loaded again.
    Reload,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunStatus {
    /// The model stopped with nothing pending.
    Completed,
    /// The run was aborted.
    Aborted,
    /// The run ended on an error.
    Error {
        /// What went wrong.
        message: String,
    },
}

/// Something that happened in a session. Delivered as the `event` notification, in order, to the
/// plugins that subscribed to its [`EventKind`]; never answered, and never waited for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginEvent {
    /// A session started.
    SessionStart {
        /// Why.
        reason: SessionStartReason,
    },
    /// A session is about to be replaced.
    SessionEnd {
        /// Why.
        reason: SessionEndReason,
    },
    /// Input was accepted and a run began.
    RunStart,
    /// A run ended.
    RunEnd {
        /// How.
        outcome: RunStatus,
    },
    /// A provider request is about to be made, after the `context` hook.
    TurnStart,
    /// The tool results of a turn were appended, before notices and steers are taken.
    TurnEnd,
    /// A complete message was appended to the conversation.
    MessageEnd {
        /// The message.
        message: Message,
    },
    /// A tool call is about to run, with the arguments it will run with.
    ToolStart {
        /// The call.
        call: ToolCall,
    },
    /// A running tool reported partial output.
    ToolProgress {
        /// The id of the call.
        id: String,
        /// What it has produced so far.
        output: ToolOutput,
    },
    /// A tool call finished, after the `tool_result` hook.
    ToolEnd {
        /// The id of the call.
        id: String,
        /// The result the model gets.
        result: ToolResult,
    },
}

/// A kind of [`PluginEvent`], which a plugin subscribes to in its `Manifest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// [`PluginEvent::SessionStart`].
    SessionStart,
    /// [`PluginEvent::SessionEnd`].
    SessionEnd,
    /// [`PluginEvent::RunStart`].
    RunStart,
    /// [`PluginEvent::RunEnd`].
    RunEnd,
    /// [`PluginEvent::TurnStart`].
    TurnStart,
    /// [`PluginEvent::TurnEnd`].
    TurnEnd,
    /// [`PluginEvent::MessageEnd`].
    MessageEnd,
    /// [`PluginEvent::ToolStart`].
    ToolStart,
    /// [`PluginEvent::ToolProgress`].
    ToolProgress,
    /// [`PluginEvent::ToolEnd`].
    ToolEnd,
}

impl EventKind {
    /// Every kind, for a plugin that observes everything.
    pub const ALL: [Self; 10] = [
        Self::SessionStart,
        Self::SessionEnd,
        Self::RunStart,
        Self::RunEnd,
        Self::TurnStart,
        Self::TurnEnd,
        Self::MessageEnd,
        Self::ToolStart,
        Self::ToolProgress,
        Self::ToolEnd,
    ];
}

impl PluginEvent {
    /// The kind a plugin subscribes to in order to receive this event.
    #[must_use]
    pub fn kind(&self) -> EventKind {
        match self {
            Self::SessionStart { .. } => EventKind::SessionStart,
            Self::SessionEnd { .. } => EventKind::SessionEnd,
            Self::RunStart => EventKind::RunStart,
            Self::RunEnd { .. } => EventKind::RunEnd,
            Self::TurnStart => EventKind::TurnStart,
            Self::TurnEnd => EventKind::TurnEnd,
            Self::MessageEnd { .. } => EventKind::MessageEnd,
            Self::ToolStart { .. } => EventKind::ToolStart,
            Self::ToolProgress { .. } => EventKind::ToolProgress,
            Self::ToolEnd { .. } => EventKind::ToolEnd,
        }
    }
}
