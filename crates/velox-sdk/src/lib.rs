//! The velox plugin SDK.
//!
//! Write a plugin by implementing [`Provider`], [`Tool`] and [`Command`] and registering them on a
//! [`PluginBuilder`]; [`build`](PluginBuilder::build) returns the [`Plugin`] the Core loads. The
//! types they work with ([`Request`], [`ProviderEvent`], [`ToolOutput`], [`ToolCx`] and so on)
//! are exported from this crate.
//!
//! A plugin that runs as its own process ends its `main` with [`run`], which serves the plugin
//! over stdio until the Core closes the pipe. tokio stays hidden behind it.
#![deny(missing_docs)]

mod builder;
mod command;
pub mod cost;
mod hooks;
mod provider;
pub mod replay;
mod serve;
pub mod sse;
mod tool;

pub use builder::PluginBuilder;
pub use command::{Command, CommandError};
pub use hooks::SystemPrompt;
pub use provider::Provider;
pub use serve::run;
pub use sse::SseParser;
pub use tool::{Tool, ToolError};
pub use velox_plugin::{
    BoxFuture, Cancel, CommandCx, EventSink, EventStream, Plugin, ProviderCx, ToolCx,
};
pub use velox_protocol::{
    AssistantBlock, AssistantMessage, AuthMethod, CommandDeclaration, Completion, ContentBlock,
    Cost, CostRates, CostTier, Credential, DisplayLines, DisplayRequest, ExecutionMode, Hook,
    InitializeParams, Manifest, Message, Modality, Model, ModelCost, Origin, PROTOCOL_VERSION,
    PluginError, PromptSection, ProviderDeclaration, ProviderError, ProviderErrorKind,
    ProviderEvent, Request, Role, StopReason, StyledLine, StyledSpan, ThinkingLevel, ToolCall,
    ToolDeclaration, ToolOutput, ToolResult, Usage,
};
