//! Provider-neutral conversation messages.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::cost::Cost;
use crate::tool::{ToolCall, ToolResult};

/// One message of the conversation, as sent to and received from providers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    /// Text the user typed.
    User {
        /// The message text.
        text: String,
    },
    /// What the model answered.
    Assistant(AssistantMessage),
    /// Something a plugin left for the model rather than the user, taken at a boundary of a run.
    /// Providers send it as a user-role message that says who it is from.
    AgentNotice {
        /// The id of the plugin that left it.
        plugin: String,
        /// What it told the model.
        text: String,
    },
    /// What a tool call returned.
    ToolResult {
        /// The id of the call this answers.
        call_id: String,
        /// What the tool returned, success or failure.
        #[serde(flatten)]
        result: ToolResult,
    },
}

impl Message {
    /// A user message with the given text.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::User { text: text.into() }
    }
}

/// A complete assistant message, assembled by the Core from provider events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
                AssistantBlock::Thinking { .. } | AssistantBlock::ToolCall(_) => None,
            })
            .collect()
    }

    /// The tool calls, in the order the model made them.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(|block| match block {
            AssistantBlock::ToolCall(call) => Some(call),
            AssistantBlock::Text { .. } | AssistantBlock::Thinking { .. } => None,
        })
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
        /// The reasoning text; empty for a redacted block.
        text: String,
        /// What the provider that produced the block needs back to accept it in a later request
        /// (Anthropic's signature, a redacted payload). Opaque to everyone else.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_data: Option<serde_json::Value>,
    },
    /// A call to one of the tools.
    ToolCall(ToolCall),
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
    /// The request failed part-way. Only the Core sets it, on the partial message it keeps;
    /// a provider ends a failed stream with a `ProviderError` instead.
    Error,
    /// The user (or a plugin) aborted the run while the message was streaming. Only the Core
    /// sets it, on the partial message it keeps.
    Aborted,
}

/// Token counts for one request, and what they cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    /// Input tokens that were not read from or written to the cache.
    pub input: u64,
    /// Output tokens, reasoning included.
    pub output: u64,
    /// Input tokens read from the cache.
    #[serde(default)]
    pub cache_read: u64,
    /// Input tokens written to the cache, with the default retention.
    #[serde(default)]
    pub cache_write: u64,
    /// Input tokens written to the cache with the one-hour retention; counted apart from
    /// `cache_write`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<u64>,
    /// The part of `output` spent on reasoning, when the provider says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    /// What the request cost; the provider fills it from the model's rates, and leaves it empty
    /// when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
}

impl Usage {
    /// Every token the model read, cached or not.
    #[must_use]
    pub fn total_input(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.cache_write_1h.unwrap_or(0)
    }
}
