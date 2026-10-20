//! Commands: what a plugin lets the user run by typing a slash.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A command a plugin offers the user, as declared in the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandDeclaration {
    /// What the user types after the slash. Unique across all loaded plugins, and never a name
    /// the Core reserves for itself.
    pub name: String,
    /// What the command does, shown next to it in completion.
    pub description: String,
    /// Whether the plugin completes the command's arguments: the Core only sends `complete`
    /// requests for a command that says so.
    #[serde(default)]
    pub completes: bool,
}

/// One way to finish what the user has typed after a command's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Completion {
    /// What replaces the argument text.
    pub value: String,
    /// What choosing it does, shown next to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl Completion {
    /// A completion with no description.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            description: None,
        }
    }

    /// The same completion with a description.
    #[must_use]
    pub fn described(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}
