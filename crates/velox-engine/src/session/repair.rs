//! Closing tool calls that never got a result.
//!
//! A run that died between an assistant message and its tool results leaves calls the model
//! never saw answered, which providers reject. Resuming answers them with an error result.

use std::collections::HashSet;

use velox_protocol::{Message, ToolResult};

const UNANSWERED: &str =
    "The session ended before this tool call returned, so it may or may not have run.";

/// `messages` with an error result added for every tool call that has none, right after the
/// results the assistant message already has. Complete histories come back unchanged.
pub(super) fn answer_orphaned_calls(messages: Vec<Message>) -> Vec<Message> {
    let mut repaired = Vec::with_capacity(messages.len());
    let mut messages = messages.into_iter().peekable();
    while let Some(message) = messages.next() {
        let Message::Assistant(assistant) = &message else {
            repaired.push(message);
            continue;
        };
        let mut unanswered: Vec<String> =
            assistant.tool_calls().map(|call| call.id.clone()).collect();
        repaired.push(message);

        let mut answered = HashSet::new();
        while let Some(result) = messages.next_if(|next| matches!(next, Message::ToolResult { .. }))
        {
            if let Message::ToolResult { call_id, .. } = &result {
                answered.insert(call_id.clone());
            }
            repaired.push(result);
        }
        unanswered.retain(|id| !answered.contains(id));
        repaired.extend(unanswered.into_iter().map(|call_id| Message::ToolResult {
            call_id,
            result: ToolResult::error(UNANSWERED),
        }));
    }
    repaired
}

#[cfg(test)]
mod tests {
    use velox_protocol::{AssistantBlock, AssistantMessage, Origin, StopReason, ToolCall};

    use super::*;

    fn assistant_calling(ids: &[&str]) -> Message {
        Message::Assistant(AssistantMessage {
            content: ids
                .iter()
                .map(|id| {
                    AssistantBlock::ToolCall(ToolCall {
                        id: (*id).to_owned(),
                        name: "read".to_owned(),
                        args: serde_json::Value::Null,
                    })
                })
                .collect(),
            origin: Origin {
                provider: "p".to_owned(),
                model: "m".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::ToolUse,
        })
    }

    fn result(id: &str) -> Message {
        Message::ToolResult {
            call_id: id.to_owned(),
            result: ToolResult::error("x"),
        }
    }

    fn call_ids(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .map(|message| match message {
                Message::User { .. } => "user".to_owned(),
                Message::AgentNotice { .. } => "notice".to_owned(),
                Message::Assistant(_) => "assistant".to_owned(),
                Message::ToolResult { call_id, .. } => format!("result {call_id}"),
            })
            .collect()
    }

    #[test]
    fn a_complete_history_is_unchanged() {
        let history = vec![
            Message::user("hi"),
            assistant_calling(&["a", "b"]),
            result("b"),
            result("a"),
            Message::user("next"),
        ];
        assert_eq!(answer_orphaned_calls(history.clone()), history);
    }

    #[test]
    fn missing_results_follow_the_results_that_exist() {
        let repaired = answer_orphaned_calls(vec![
            Message::user("hi"),
            assistant_calling(&["a", "b", "c"]),
            result("b"),
            Message::user("next"),
        ]);
        assert_eq!(
            call_ids(&repaired),
            [
                "user",
                "assistant",
                "result b",
                "result a",
                "result c",
                "user"
            ]
        );
    }

    #[test]
    fn a_call_at_the_end_of_history_is_answered_with_an_error() {
        let repaired = answer_orphaned_calls(vec![Message::user("hi"), assistant_calling(&["a"])]);
        let Some(Message::ToolResult { result, .. }) = repaired.last() else {
            panic!("expected a result, got {repaired:?}");
        };
        assert!(result.is_error);
    }
}
