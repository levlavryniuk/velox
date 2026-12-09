//! The velox plugin SDK.
//!
//! Write a plugin by implementing [`Provider`], [`Tool`] and [`Command`] and registering them on a
//! [`PluginBuilder`]; [`build`](PluginBuilder::build) returns the [`Plugin`] the Core loads. The
//! types they work with ([`Request`], [`ProviderEvent`], [`ToolOutput`], [`ToolCx`] and so on)
//! are exported from this crate.
//!
//! A plugin that runs as its own process ends its `main` with [`run`], which serves the plugin
//! over stdio until the Core closes the pipe. tokio stays hidden behind it.
//!
//! # Example
//!
//! A plugin with one tool:
//!
//! ```no_run
//! use std::process::ExitCode;
//!
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//! use velox_sdk::{PluginBuilder, Tool, ToolCx, ToolError, ToolOutput};
//!
//! struct Hello;
//!
//! #[derive(Deserialize, JsonSchema)]
//! struct HelloArgs {
//!     /// Who to greet.
//!     name: String,
//! }
//!
//! impl Tool for Hello {
//!     const NAME: &'static str = "hello";
//!     const DESCRIPTION: &'static str = "Greet someone by name.";
//!     type Args = HelloArgs;
//!
//!     async fn call(&self, args: HelloArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
//!         Ok(ToolOutput::text(format!("Hello, {}!", args.name)))
//!     }
//! }
//!
//! fn main() -> ExitCode {
//!     velox_sdk::run(PluginBuilder::new("hello").tool(Hello))
//! }
//! ```
#![deny(missing_docs)]

mod builder;
mod command;
mod core_rpc;
pub mod cost;
mod hooks;
#[cfg(feature = "http")]
pub mod http;
pub mod login;
mod provider;
pub mod replay;
mod serve;
pub mod sse;
mod tool;

pub use builder::PluginBuilder;
pub use command::{Command, CommandError};
pub use hooks::{
    AmendHook, ContextHook, InputHook, Observer, SystemPrompt, ToolCallHook, ToolResultHook,
};
pub use provider::{Provider, tool_arguments};
pub use serve::run;
pub use sse::{MAX_SSE_BYTES, SseParser, SseTooLong};
pub use tool::{Tool, ToolError};
pub use velox_plugin::{
    BoxFuture, Cancel, CommandCx, CoreHandle, CoreLink, EventCx, EventSink, EventStream, HookCx,
    LoginCx, Plugin, ProviderCx, Reply, ToolCx,
};
pub use velox_protocol::{
    ActiveModel, AmendParams, Answer, AssistantBlock, AssistantMessage, AuthMethod, AvailableModel,
    Choice, CommandDeclaration, Completion, ContentBlock, CoreRequest, Cost, CostRates, CostTier,
    Credential, Delivery, Dialog, DialogKind, DialogOutcome, DisplayLines, DisplayRequest,
    EventKind, ExecutionMode, Hook, HostInfo, Image, InitializeParams, Input, InputAction,
    InputSource, LoginNotice, Manifest, Message, Modality, Model, ModelCost, ModelSelection,
    NotifyLevel, Origin, PROTOCOL_VERSION, PluginEntry, PluginError, PluginEvent, PromptSection,
    ProviderDeclaration, ProviderError, ProviderErrorKind, ProviderEvent, Question, QuestionAnswer,
    QuestionnaireAnswer, Request, Role, RunStatus, SessionEndReason, SessionStartReason,
    StopReason, StyledLine, StyledSpan, TextWithImages, ThinkingLevel, ToolCall, ToolCallAction,
    ToolDeclaration, ToolOutput, ToolResult, Usage,
};
