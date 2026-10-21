//! The events a Front-end receives from a run.

use std::sync::Arc;

use tokio::sync::mpsc;
use velox_protocol::{
    DisplayLines, Message, PluginEvent, RunStatus, ToolCall, ToolOutput, ToolResult,
};

use crate::error::RunError;
use crate::plugin_events::PluginEvents;

/// Something that happened during a run.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Input was accepted and the run began. Input that a plugin's `input` hook consumed starts
    /// no run: its events are just [`Event::RunEnd`].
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

/// Where a run reports to: the Front-end, which is shown everything, and the plugins, which are
/// told the plugin-visible part of it.
///
/// The two sets of events are separate on purpose, so that each can change without the other
/// following; [`plugin_event`] is the one place that says how they relate.
#[derive(Clone)]
pub(crate) struct Emitter {
    frontend: mpsc::UnboundedSender<Event>,
    plugins: Arc<PluginEvents>,
}

impl Emitter {
    pub(crate) fn new(frontend: mpsc::UnboundedSender<Event>, plugins: Arc<PluginEvents>) -> Self {
        Self { frontend, plugins }
    }

    /// Shows `event` to the Front-end, and tells the plugins when it is one of theirs.
    pub(crate) fn send(&self, event: Event) {
        if let Some(observed) = plugin_event(&event) {
            self.plugins.publish(&observed);
        }
        self.show(event);
    }

    /// Shows `event` to the Front-end only.
    pub(crate) fn show(&self, event: Event) {
        // A Front-end that stopped listening has nothing left to tell; the run still finishes.
        self.frontend.send(event).ok();
    }

    /// Tells the plugins `event`, which the Front-end does not see.
    pub(crate) fn publish(&self, event: &PluginEvent) {
        self.plugins.publish(event);
    }

    /// Tells the user that something went wrong that did not stop the run.
    pub(crate) fn warn(&self, text: String) {
        self.show(Event::Warning { text });
    }
}

/// The plugin event for a Front-end event, if plugins observe it.
fn plugin_event(event: &Event) -> Option<PluginEvent> {
    Some(match event {
        Event::RunStart => PluginEvent::RunStart,
        Event::MessageEnd(message) => PluginEvent::MessageEnd {
            message: message.clone(),
        },
        Event::ToolStart { call, .. } => PluginEvent::ToolStart { call: call.clone() },
        Event::ToolProgress { id, output, .. } => PluginEvent::ToolProgress {
            id: id.clone(),
            output: output.clone(),
        },
        Event::ToolEnd { id, result, .. } => PluginEvent::ToolEnd {
            id: id.clone(),
            result: result.clone(),
        },
        Event::RunEnd(outcome) => PluginEvent::RunEnd {
            outcome: match outcome {
                RunOutcome::Completed => RunStatus::Completed,
                RunOutcome::Aborted => RunStatus::Aborted,
                RunOutcome::Failed(error) => RunStatus::Failed {
                    message: error.to_string(),
                },
            },
        },
        Event::Warning { .. } | Event::TextDelta { .. } | Event::ThinkingDelta { .. } => {
            return None;
        }
    })
}
