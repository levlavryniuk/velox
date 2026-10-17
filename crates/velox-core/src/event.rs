//! The events a Front-end receives from a run.

use tokio::sync::mpsc;
use velox_protocol::Message;

use crate::error::RunError;

/// Something that happened during a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Input was accepted and the run began.
    RunStart,
    /// A piece of answer text is streaming in.
    TextDelta {
        /// The text.
        text: String,
    },
    /// A piece of reasoning text is streaming in.
    ThinkingDelta {
        /// The text.
        text: String,
    },
    /// A complete message was appended to the conversation.
    MessageEnd(Message),
    /// The run is over. Always the last event.
    RunEnd(RunOutcome),
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// The model finished.
    Completed,
    /// The run failed.
    Failed(RunError),
}

/// The stream of [`Event`]s for one run, ending after [`Event::RunEnd`].
#[derive(Debug)]
pub struct Events {
    receiver: mpsc::UnboundedReceiver<Event>,
}

impl Events {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<Event>) -> Self {
        Self { receiver }
    }

    /// The next event, or `None` once the run is over and every event was delivered.
    pub async fn recv(&mut self) -> Option<Event> {
        self.receiver.recv().await
    }
}
