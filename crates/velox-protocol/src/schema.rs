//! The JSON Schema of every wire type.

use schemars::SchemaGenerator;
use schemars::generate::SchemaSettings;
use serde_json::{Value, json};

use crate::{
    ActiveModel, AmendParams, AvailableModel, CallToolParams, CancelParams, CompleteParams,
    ContextParams, CoreRequest, DialogOutcome, DisplayParams, HostInfo, InitializeParams, Input,
    InputAction, LoginParams, Manifest, Message, Model, ModelsParams, PluginEntry, PluginError,
    PluginEvent, PromptSection, ProviderError, ProviderEvent, Request, RpcError, RunCommandParams,
    StreamEventParams, StreamParams, StyledLine, ToolCall, ToolCallAction, ToolOutput,
    ToolProgressParams, ToolResult, ToolResultParams,
};

/// The JSON Schema (draft 2020-12) of the wire types, one `$defs` entry per type.
///
/// The listed types are the roots; the types they contain are pulled in by reference. A new
/// wire type must be reachable from one of them, or be added to the list.
#[must_use]
pub fn schema() -> Value {
    let mut generator = SchemaGenerator::new(SchemaSettings::draft2020_12());
    generator.subschema_for::<InitializeParams>();
    generator.subschema_for::<Manifest>();
    generator.subschema_for::<PluginError>();
    generator.subschema_for::<PromptSection>();
    generator.subschema_for::<Model>();
    generator.subschema_for::<Request>();
    generator.subschema_for::<Message>();
    generator.subschema_for::<ProviderEvent>();
    generator.subschema_for::<ProviderError>();
    generator.subschema_for::<ToolOutput>();
    generator.subschema_for::<ToolResult>();
    generator.subschema_for::<RpcError>();
    generator.subschema_for::<ModelsParams>();
    generator.subschema_for::<LoginParams>();
    generator.subschema_for::<StreamParams>();
    generator.subschema_for::<StreamEventParams>();
    generator.subschema_for::<CallToolParams>();
    generator.subschema_for::<ToolProgressParams>();
    generator.subschema_for::<DisplayParams>();
    generator.subschema_for::<StyledLine>();
    generator.subschema_for::<RunCommandParams>();
    generator.subschema_for::<CompleteParams>();
    generator.subschema_for::<CancelParams>();
    generator.subschema_for::<Input>();
    generator.subschema_for::<InputAction>();
    generator.subschema_for::<ContextParams>();
    generator.subschema_for::<ToolCall>();
    generator.subschema_for::<ToolCallAction>();
    generator.subschema_for::<ToolResultParams>();
    generator.subschema_for::<AmendParams>();
    generator.subschema_for::<PluginEvent>();
    generator.subschema_for::<CoreRequest>();
    generator.subschema_for::<PluginEntry>();
    generator.subschema_for::<ActiveModel>();
    generator.subschema_for::<AvailableModel>();
    generator.subschema_for::<HostInfo>();
    generator.subschema_for::<DialogOutcome>();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "velox plugin protocol",
        "$defs": generator.take_definitions(true),
    })
}
