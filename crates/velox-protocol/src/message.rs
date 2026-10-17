//! Provider-neutral conversation messages.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One message of the conversation, as sent to and received from providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    /// Text the user typed.
    User {
        /// The message text.
        text: String,
    },
    /// What the model answered.
    Assistant(AssistantMessage),
}

impl Message {
    /// A user message with the given text.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::User { text: text.into() }
    }
}

/// A complete assistant message, assembled by the Core from provider events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AssistantMessage {
    /// The content blocks, in the order the model produced them.
    pub content: Vec<AssistantBlock>,
    /// The provider and model that produced it.
    pub origin: Origin,
    /// Token counts reported for the request, when the provider reported any.
    pub usage: Option<Usage>,
    /// Why the model stopped.
    pub stop_reason: StopReason,
}

impl AssistantMessage {
    /// The concatenated text blocks, leaving out thinking.
    #[must_use]
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text { text } => Some(text.as_str()),
                AssistantBlock::Thinking { .. } => None,
            })
            .collect()
    }
}

/// One block of an assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantBlock {
    /// Answer text.
    Text {
        /// The text.
        text: String,
    },
    /// Reasoning the model exposed.
    Thinking {
        /// The reasoning text.
        text: String,
    },
}

/// The provider and model an assistant message came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Origin {
    /// Provider id.
    pub provider: String,
    /// Model id, as the provider knows it.
    pub model: String,
}

/// Why a model stopped producing output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The model finished its answer.
    Stop,
    /// The model hit its output limit.
    Length,
    /// The model wants to call tools.
    ToolUse,
}

/// Raw token counts for one request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
}
