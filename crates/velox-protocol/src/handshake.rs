//! The `initialize` handshake.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::command::CommandDeclaration;
use crate::credential::AuthMethod;
use crate::event::EventKind;
use crate::hook::Hook;
use crate::tool::ToolDeclaration;

/// The protocol version spoken across the seam, as `major.minor`. A plugin whose major version
/// differs is refused; see [`is_compatible`].
pub const PROTOCOL_VERSION: &str = "4.0";

/// Whether a plugin speaking protocol `version` can be loaded by a Core speaking
/// [`PROTOCOL_VERSION`]: the major versions must match. Minor versions only add optional
/// capabilities. A version that is not `major.minor` is incompatible.
#[must_use]
pub fn is_compatible(version: &str) -> bool {
    fn major(version: &str) -> Option<u64> {
        version.split('.').next()?.parse().ok()
    }
    major(version).is_some_and(|theirs| Some(theirs) == major(PROTOCOL_VERSION))
}

/// What the Core sends in the handshake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeParams {
    /// The protocol version the Core speaks.
    pub protocol: String,
    /// The plugin's `[plugin.config]` section as JSON; an empty object when absent.
    pub config: serde_json::Value,
}

/// What a plugin reports in the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Manifest {
    /// The plugin id; must equal the id of its config entry.
    pub id: String,
    /// The protocol version the plugin speaks.
    pub protocol: String,
    /// The providers it contributes.
    pub providers: Vec<ProviderDeclaration>,
    /// The tools it contributes; names are unique within the plugin.
    #[serde(default)]
    pub tools: Vec<ToolDeclaration>,
    /// The commands it contributes; names are unique within the plugin.
    #[serde(default)]
    pub commands: Vec<CommandDeclaration>,
    /// The hooks it subscribes to.
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// The kinds of plugin event it wants to be told about.
    #[serde(default)]
    pub events: Vec<EventKind>,
    /// JSON Schema of the plugin's `[plugin.config]` section, which the setup wizard prompts
    /// from; `None` when the plugin takes no config.
    #[serde(default)]
    pub config_schema: Option<serde_json::Value>,
}

/// A provider a plugin contributes, as reported in the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderDeclaration {
    /// The provider id; models are addressed as `provider_id/model_id`.
    pub id: String,
    /// The ways to log in. Empty for a provider that needs no credential.
    #[serde(default)]
    pub auth: Vec<AuthMethod>,
}

impl ProviderDeclaration {
    /// A provider that needs no credential.
    #[must_use]
    pub fn keyless(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            auth: Vec::new(),
        }
    }

    /// Whether the Core must have a stored credential before it calls this provider.
    #[must_use]
    pub fn needs_credential(&self) -> bool {
        !self.auth.is_empty()
    }
}

/// A plugin call failed. At the handshake, most often an invalid config section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{message}")]
pub struct PluginError {
    /// Human-readable detail.
    pub message: String,
    /// The JSON Schema of the plugin's `[plugin.config]` section, when the plugin refused its
    /// `initialize` because that section is invalid. A plugin that cannot start without config
    /// has no manifest to report the schema in, and the setup wizard needs it to ask for the
    /// fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_schema: Option<serde_json::Value>,
}

impl PluginError {
    /// An error with the given message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            config_schema: None,
        }
    }

    /// This error, saying that `schema` describes the config the plugin wants.
    #[must_use]
    pub fn with_config_schema(mut self, schema: serde_json::Value) -> Self {
        self.config_schema = Some(schema);
        self
    }
}
