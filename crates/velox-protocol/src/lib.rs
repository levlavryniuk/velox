//! The velox plugin wire protocol: the data that crosses the seam between the Core and a plugin.
//!
//! Everything here is owned and serializable, and nothing else lives here: no traits, no
//! runtime. It is the source of the JSON Schema in `docs/user/schema.json`, which is what plugin
//! authors in other languages read. The Rust-only call plumbing is in `velox-plugin`.
#![deny(missing_docs)]

mod command;
mod core_call;
mod cost;
mod credential;
mod event;
mod handshake;
mod hook;
mod message;
mod methods;
mod model;
mod provider;
mod rpc;
mod schema;
mod styled;
mod tool;
mod ui;

pub use command::{CommandDeclaration, Completion};
pub use core_call::{
    ActiveModel, AvailableModel, CoreRequest, Delivery, HostInfo, ModelSelection, PluginEntry,
};
pub use cost::{Cost, CostRates, CostTier, ModelCost};
pub use credential::{AuthMethod, Credential};
pub use event::{EventKind, PluginEvent, RunStatus, SessionEndReason, SessionStartReason};
pub use handshake::{
    InitializeParams, Manifest, PROTOCOL_VERSION, PluginError, ProviderDeclaration, is_compatible,
};
pub use hook::{
    AmendParams, ContextParams, Hook, Input, InputAction, InputSource, PromptSection,
    ToolCallAction, ToolResultParams,
};
pub use message::{
    AssistantBlock, AssistantMessage, Message, Origin, StopReason, TextWithImages, Usage,
};
pub use methods::{
    CallToolParams, CancelParams, CompleteParams, DisplayLines, DisplayParams, DisplayRequest,
    LoginParams, ModelsParams, RefreshParams, RunCommandParams, StreamEventParams, StreamParams,
    ToolProgressParams, method,
};
pub use model::{Modality, Model, ThinkingLevel};
pub use provider::{ProviderError, ProviderErrorKind, ProviderEvent, Request};
pub use rpc::{Frame, FrameError, RpcError};
pub use schema::schema;
pub use styled::{Role, StyledLine, StyledSpan};
pub use tool::{
    ContentBlock, ExecutionMode, Image, ToolCall, ToolDeclaration, ToolOutput, ToolResult,
};
pub use ui::{
    Answer, Choice, Dialog, DialogKind, DialogOutcome, LoginNotice, NotifyLevel, Question,
    QuestionAnswer, QuestionnaireAnswer,
};
