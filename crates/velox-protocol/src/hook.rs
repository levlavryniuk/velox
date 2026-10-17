//! Hooks: the points where a plugin intercepts the Core's work.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A hook a plugin can subscribe to in its [`Manifest`](crate::Manifest).
///
/// The Core only calls a hook on the plugins that subscribed to it. Hooks run as a chain in
/// config order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Hook {
    /// Contributes [`PromptSection`]s to the system prompt, at the start of every run.
    SystemPrompt,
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
