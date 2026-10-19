//! The provider-facing data: what a request carries, what a stream emits, how a call fails.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::message::{Message, StopReason, Usage};
use crate::model::ThinkingLevel;
use crate::tool::{ToolCall, ToolDeclaration};

/// What the Core sends a provider for one model request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Request {
    /// The model id, as the provider knows it.
    pub model: String,
    /// The system prompt; empty when there is none.
    pub system: String,
    /// The conversation so far.
    pub messages: Vec<Message>,
    /// The tools the model may call.
    #[serde(default)]
    pub tools: Vec<ToolDeclaration>,
    /// The requested thinking level, already clamped to what the model supports.
    pub thinking: ThinkingLevel,
    /// Cap on output tokens, when the Core wants one.
    pub max_output: Option<u32>,
}

/// One event of a streamed response. The Core assembles these into the assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderEvent {
    /// A piece of answer text.
    TextDelta {
        /// The text.
        text: String,
    },
    /// A piece of reasoning text.
    ThinkingDelta {
        /// The text.
        text: String,
    },
    /// The thinking block being streamed is complete. `provider_data` is attached to it; see
    /// [`AssistantBlock::Thinking`](crate::AssistantBlock::Thinking). Without a preceding
    /// `ThinkingDelta` it is a block of its own with no text, which is how a redacted block
    /// arrives (and carrying no data either, it is ignored). The next `ThinkingDelta` starts a new block.
    ThinkingEnd {
        /// What the provider needs back with this block.
        provider_data: Option<serde_json::Value>,
    },
    /// A complete tool call. A provider assembles it from the model's streamed fragments and
    /// sends it only once its arguments are complete.
    ToolCall(ToolCall),
    /// Token counts; the latest one wins.
    Usage(Usage),
    /// The response is complete. Always the last event of a successful stream.
    Done {
        /// Why the model stopped.
        stop_reason: StopReason,
    },
}

/// A failed provider call, classified so the Core can decide whether to retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{message}")]
pub struct ProviderError {
    /// What went wrong.
    pub kind: ProviderErrorKind,
    /// Whether retrying the same request may succeed.
    pub retryable: bool,
    /// How long the service asked the caller to wait.
    pub retry_after: Option<Duration>,
    /// Human-readable detail.
    pub message: String,
}

impl ProviderError {
    /// An error of `kind`; retryable by default for rate limits, overload and network failures.
    #[must_use]
    pub fn new(kind: ProviderErrorKind, message: impl Into<String>) -> Self {
        let retryable = matches!(
            kind,
            ProviderErrorKind::RateLimit
                | ProviderErrorKind::Overloaded
                | ProviderErrorKind::Network
        );
        Self {
            kind,
            retryable,
            retry_after: None,
            message: message.into(),
        }
    }

    /// Records how long the service asked the caller to wait.
    #[must_use]
    pub fn with_retry_after(mut self, retry_after: Duration) -> Self {
        self.retry_after = Some(retry_after);
        self
    }
}

/// The class of a provider failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderErrorKind {
    /// Missing or rejected credentials.
    Auth,
    /// Too many requests.
    RateLimit,
    /// The service is overloaded or unavailable.
    Overloaded,
    /// The connection failed or dropped.
    Network,
    /// The input exceeds the model's context window.
    ContextOverflow,
    /// The service rejected the request itself.
    InvalidRequest,
    /// The call was cancelled by the Core.
    Cancelled,
    /// Anything else.
    Other,
}
