//! The JSON Schema of every wire type.

use schemars::SchemaGenerator;
use schemars::generate::SchemaSettings;
use serde_json::{Value, json};

use crate::{
    InitializeParams, Manifest, Message, Model, PluginError, PromptSection, ProviderError,
    ProviderEvent, Request, ToolOutput, ToolResult,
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
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "velox plugin protocol",
        "$defs": generator.take_definitions(true),
    })
}
