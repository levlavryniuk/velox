//! The provider contract: request in, events out.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::message::{Message, StopReason, Usage};
use crate::model::{Model, ThinkingLevel};

/// A connection from the Core to an LLM service: its models and streaming.
///
/// Authors write `async fn` in their impl; the `Send` bound on the returned futures is what the
/// Core needs to drive them from any task. Providers never retry: they classify failures with
/// [`ProviderError`] and the Core decides.
pub trait Provider: Send + Sync + 'static {
    /// The provider id; models are addressed as `provider_id/model_id`.
    fn id(&self) -> &str;

    /// The models this provider offers. May be a static list.
    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send;

    /// Runs one request, pushing events into `sink` as they arrive.
    ///
    /// Returns `Ok` once the stream ended with [`ProviderEvent::Done`]. On [`Cancel`] it stops
    /// and returns [`ProviderErrorKind::Cancelled`].
    fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> impl Future<Output = Result<(), ProviderError>> + Send;
}

/// What the Core sends a provider for one model request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The model id, as the provider knows it.
    pub model: String,
    /// The system prompt; empty when there is none.
    pub system: String,
    /// The conversation so far.
    pub messages: Vec<Message>,
    /// The requested thinking level, already clamped to what the model supports.
    pub thinking: ThinkingLevel,
    /// Cap on output tokens, when the Core wants one.
    pub max_output: Option<u32>,
}

/// One event of a streamed response. The Core assembles these into the assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Token counts; the latest one wins.
    Usage(Usage),
    /// The response is complete. Always the last event of a successful stream.
    Done {
        /// Why the model stopped.
        stop_reason: StopReason,
    },
}

/// A failed provider call, classified so the Core can decide whether to retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The call was cancelled through [`Cancel`].
    Cancelled,
    /// Anything else.
    Other,
}

/// Per-call context handed to a provider.
#[derive(Debug, Clone, Default)]
pub struct ProviderCx {
    cancel: Cancel,
}

impl ProviderCx {
    /// A context whose calls are cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self { cancel }
    }

    /// The token signalling that the Core wants the call to stop.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// A cancellation token. Clones share one flag.
#[derive(Debug, Clone)]
pub struct Cancel {
    flag: Arc<watch::Sender<bool>>,
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancel {
    /// A token that has not been cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flag: Arc::new(watch::channel(false).0),
        }
    }

    /// Signals cancellation to every clone.
    pub fn cancel(&self) {
        self.flag.send_replace(true);
    }

    /// Whether [`cancel`](Self::cancel) has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.flag.borrow()
    }

    /// Resolves once the token is cancelled.
    pub async fn cancelled(&self) {
        let mut receiver = self.flag.subscribe();
        if receiver.wait_for(|cancelled| *cancelled).await.is_err() {
            // Unreachable while `self` holds the sender; never resolve rather than report a
            // cancellation nobody asked for.
            std::future::pending::<()>().await;
        }
    }
}

/// Where a provider pushes the events of one stream.
#[derive(Debug, Clone)]
pub struct EventSink {
    sender: mpsc::UnboundedSender<ProviderEvent>,
}

impl EventSink {
    /// A sink and the stream that receives what is pushed into it.
    #[must_use]
    pub fn channel() -> (Self, EventStream) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, EventStream { receiver })
    }

    /// Pushes an event. If nobody is listening any more the event is dropped: the Core ends a
    /// run by cancelling, not by closing the stream.
    pub fn push(&self, event: ProviderEvent) {
        self.sender.send(event).ok();
    }
}

/// The receiving end of an [`EventSink`].
#[derive(Debug)]
pub struct EventStream {
    receiver: mpsc::UnboundedReceiver<ProviderEvent>,
}

impl EventStream {
    /// The next event, or `None` once every sink is dropped and the buffer is drained.
    pub async fn recv(&mut self) -> Option<ProviderEvent> {
        self.receiver.recv().await
    }

    /// An already-buffered event, without waiting.
    pub fn try_recv(&mut self) -> Option<ProviderEvent> {
        self.receiver.try_recv().ok()
    }
}
