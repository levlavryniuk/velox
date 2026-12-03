//! The methods of the stdio transport and the params each one takes.
//!
//! Requests go from the Core to the plugin; `initialize`, `system_prompt` and the hooks take the
//! data types of the same name from the rest of this crate. A plugin answers `stream` and `call_tool`
//! with the notifications below, then with the response.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::credential::{AuthMethod, Credential};
use crate::provider::{ProviderEvent, Request};
use crate::styled::StyledLine;
use crate::tool::{ToolOutput, ToolResult};

/// The method names, as they appear in a [`Frame`](crate::Frame).
pub mod method {
    /// Request, Core to plugin: the handshake. Params: `InitializeParams`; result: `Manifest`.
    pub const INITIALIZE: &str = "initialize";
    /// Request, Core to plugin. Params: [`ModelsParams`](super::ModelsParams); result: `Model[]`.
    pub const MODELS: &str = "models";
    /// Request, Core to plugin. Params: [`RefreshParams`](super::RefreshParams); result:
    /// `Credential`.
    pub const REFRESH: &str = "refresh";
    /// Request, Core to plugin. Params: [`LoginParams`](super::LoginParams); result: `Credential`.
    /// While it runs the plugin talks to the user through `core` requests (`ask`,
    /// `notify_login`). The error is a `ProviderError`; kind `cancelled` is a user who gave up.
    pub const LOGIN: &str = "login";
    /// Request, Core to plugin. Params: [`StreamParams`](super::StreamParams); result: `null`.
    pub const STREAM: &str = "stream";
    /// Request, Core to plugin. Params: [`CallToolParams`](super::CallToolParams); result:
    /// `ToolResult`.
    pub const CALL_TOOL: &str = "call_tool";
    /// Request, Core to plugin. Params: [`RunCommandParams`](super::RunCommandParams); result:
    /// `null`. The error is a `PluginError`: why the command failed.
    pub const RUN_COMMAND: &str = "run_command";
    /// Request, Core to plugin. Params: [`CompleteParams`](super::CompleteParams); result:
    /// `Completion[]`.
    pub const COMPLETE: &str = "complete";
    /// Request, Core to plugin. No params; result: `PromptSection[]`.
    pub const SYSTEM_PROMPT: &str = "system_prompt";
    /// Request, Core to plugin. Params: `Input`; result: `InputAction`.
    pub const INPUT: &str = "input";
    /// Request, Core to plugin. Params: `ContextParams`; result: `Message[]`.
    pub const CONTEXT: &str = "context";
    /// Request, Core to plugin. Params: `ToolCall`; result: `ToolCallAction`.
    pub const TOOL_CALL: &str = "tool_call";
    /// Request, Core to plugin. Params: `ToolResultParams`; result: `ToolResult`.
    pub const TOOL_RESULT: &str = "tool_result";
    /// Request, Core to plugin. Params: `AmendParams`; result: `null`.
    pub const AMEND: &str = "amend";
    /// Notification, Core to plugin. Params: `PluginEvent`.
    pub const EVENT: &str = "event";
    /// Request, Core to plugin. Params: [`DisplayParams`](super::DisplayParams); result:
    /// `DisplayLines[]`, one per request.
    pub const DISPLAY: &str = "display";
    /// Notification, Core to plugin. Params: [`CancelParams`](super::CancelParams).
    pub const CANCEL: &str = "cancel";
    /// Notification, plugin to Core. Params: [`StreamEventParams`](super::StreamEventParams).
    pub const STREAM_EVENT: &str = "stream/event";
    /// Notification, plugin to Core. Params: [`ToolProgressParams`](super::ToolProgressParams).
    pub const TOOL_PROGRESS: &str = "tool/progress";
    /// Request, plugin to Core. Params: [`CoreRequest`](crate::CoreRequest); the result depends
    /// on the call.
    pub const CORE: &str = "core";
}

/// Params of `models`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelsParams {
    /// The provider whose models are wanted.
    pub provider: String,
    /// The provider's stored credential, if the Core has one.
    #[serde(default)]
    pub credential: Option<Credential>,
}

/// Params of `refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RefreshParams {
    /// The provider the credential belongs to.
    pub provider: String,
    /// The credential to renew.
    pub credential: Credential,
}

/// Params of `login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoginParams {
    /// The provider to log in to.
    pub provider: String,
    /// The way to log in, one the provider declared.
    pub method: AuthMethod,
}

/// Params of `stream`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StreamParams {
    /// The provider to run the request through.
    pub provider: String,
    /// The request.
    pub request: Request,
    /// The provider's stored credential, if the Core has one.
    #[serde(default)]
    pub credential: Option<Credential>,
}

/// Params of `call_tool`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CallToolParams {
    /// The tool to call.
    pub tool: String,
    /// Its arguments, already validated against the declared schema.
    pub args: serde_json::Value,
    /// The id of the call in the conversation, as in its `ToolCall`, for a tool that names what
    /// it keeps after the call. Empty from a Core older than protocol 6.3.
    #[serde(default)]
    pub call_id: String,
}

/// Params of `run_command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RunCommandParams {
    /// The command to run, without the slash.
    pub command: String,
    /// What the user typed after its name, trimmed.
    pub args: String,
}

/// Params of `complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompleteParams {
    /// The command whose arguments are being completed, without the slash.
    pub command: String,
    /// What the user has typed after its name so far.
    pub prefix: String,
}

/// Params of `cancel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CancelParams {
    /// The id of the request to cancel.
    pub id: u64,
}

/// Params of `stream/event`: one event of the stream of request `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StreamEventParams {
    /// The id of the `stream` request.
    pub id: u64,
    /// The event.
    pub event: ProviderEvent,
}

/// Params of `tool/progress`: partial output of the tool call of request `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolProgressParams {
    /// The id of the `call_tool` request.
    pub id: u64,
    /// What the tool has produced so far.
    pub output: ToolOutput,
}

/// Params of `display`: tool calls and results to render, answered in the same order.
///
/// Batched so that replaying a long session costs one round trip, not one per call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DisplayParams {
    /// What to render.
    pub requests: Vec<DisplayRequest>,
}

/// One thing a tool is asked to render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DisplayRequest {
    /// The header of a call, from its arguments.
    Call {
        /// The tool that was called.
        tool: String,
        /// Its arguments, already validated.
        args: serde_json::Value,
    },
    /// The body of a result, which is partial while the call still runs.
    Result {
        /// The tool that was called.
        tool: String,
        /// Its arguments.
        args: serde_json::Value,
        /// What the call produced so far, or finally.
        result: ToolResult,
        /// Whether the call is still running, so the result is progress.
        partial: bool,
    },
}

/// The answer to one [`DisplayRequest`]: the lines to show, or `None` to leave the rendering to
/// the Front-end's default.
pub type DisplayLines = Option<Vec<StyledLine>>;
