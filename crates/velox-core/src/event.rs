//! The events a Front-end receives from a run.

use tokio::sync::mpsc;
use velox_protocol::{DisplayLines, Message, ToolCall, ToolOutput, ToolResult};

use crate::error::RunError;

/// Something that happened during a run.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Input was accepted and the run began.
    RunStart,
    /// Something went wrong that did not stop the run, such as a plugin hook that failed.
    Warning {
        /// What happened, worded for the user.
        text: String,
    },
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
    /// A complete message was appended to the conversation. A message the user typed while the
    /// run was going (a steer) is announced here when the run takes it, not when it is typed.
    MessageEnd(Message),
    /// A tool call is about to run. Every call of the assistant message gets one, including
    /// calls that are rejected before running.
    ToolStart {
        /// The call.
        call: ToolCall,
        /// The header its tool renders for it, if the tool renders one.
        display: DisplayLines,
    },
    /// A running tool reported partial output. A tool that reports faster than the Core's
    /// pace is reported at that pace, and only its latest output is.
    ToolProgress {
        /// The `id` of the [`ToolCall`] reporting.
        id: String,
        /// What the tool passed to `cx.progress()`.
        output: ToolOutput,
        /// The body its tool renders for that output, if the tool renders one.
        display: DisplayLines,
    },
    /// A tool call finished; the result is the one the model gets. Calls in a parallel group end
    /// in completion order, not call order.
    ToolEnd {
        /// The `id` of the [`ToolCall`] that finished.
        id: String,
        /// The result, error or not.
        result: ToolResult,
        /// The body its tool renders for the result, if the tool renders one.
        display: DisplayLines,
    },
    /// The run is over. Always the last event.
    RunEnd(RunOutcome),
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// The model finished.
    Completed,
    /// The user aborted it. The conversation holds what the model had said by then, and every
    /// tool call it made is answered.
    Aborted,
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

pub(crate) fn send(events: &mpsc::UnboundedSender<Event>, event: Event) {
    // A Front-end that stopped listening has nothing left to tell; the run still finishes.
    events.send(event).ok();
}
