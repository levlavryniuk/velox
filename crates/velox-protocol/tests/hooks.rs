//! How the hooks and plugin events look on the wire, which is what plugins in other languages
//! write against.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{
    EventKind, Hook, Input, InputAction, InputSource, Message, PluginEvent, RunStatus,
    SessionStartReason, ToolCallAction, ToolResultParams,
};

#[test]
fn input_goes_out_source_tagged_and_comes_back_as_an_action() {
    let input = Input {
        text: "hi".to_owned(),
        source: InputSource::User,
    };

    assert_eq!(
        serde_json::to_value(&input).unwrap(),
        json!({ "text": "hi", "source": "user" })
    );
    assert_eq!(
        serde_json::from_value::<InputAction>(json!({ "action": "continue", "text": "hi!" }))
            .unwrap(),
        InputAction::Continue {
            text: "hi!".to_owned()
        }
    );
    assert_eq!(
        serde_json::from_value::<InputAction>(json!({ "action": "consume" })).unwrap(),
        InputAction::Consume
    );
}

#[test]
fn a_tool_call_answer_is_either_the_arguments_to_run_with_or_a_reason() {
    assert_eq!(
        serde_json::from_value::<ToolCallAction>(
            json!({ "action": "continue", "args": { "path": "a" } })
        )
        .unwrap(),
        ToolCallAction::Continue {
            args: json!({ "path": "a" })
        }
    );
    assert_eq!(
        serde_json::from_value::<ToolCallAction>(json!({ "action": "block", "reason": "no" }))
            .unwrap(),
        ToolCallAction::Block {
            reason: "no".to_owned()
        }
    );
}

#[test]
fn a_tool_result_hook_gets_the_call_and_what_it_returned() {
    let wire = json!({
        "call": { "id": "c1", "name": "read", "args": {} },
        "result": { "content": [], "details": null, "is_error": false },
    });

    let params: ToolResultParams = serde_json::from_value(wire.clone()).unwrap();

    assert_eq!(params.call.name, "read");
    assert_eq!(serde_json::to_value(params).unwrap(), wire);
}

#[test]
fn hooks_and_event_kinds_are_named_in_snake_case_in_the_manifest() {
    let hooks = [
        Hook::SystemPrompt,
        Hook::Input,
        Hook::Context,
        Hook::ToolCall,
        Hook::ToolResult,
    ];

    assert_eq!(
        serde_json::to_value(hooks).unwrap(),
        json!([
            "system_prompt",
            "input",
            "context",
            "tool_call",
            "tool_result"
        ])
    );
    assert_eq!(
        serde_json::to_value(EventKind::ALL).unwrap(),
        json!([
            "session_start",
            "session_end",
            "run_start",
            "run_end",
            "turn_start",
            "turn_end",
            "message_end",
            "tool_start",
            "tool_progress",
            "tool_end"
        ])
    );
}

#[test]
fn an_event_is_tagged_by_type_and_knows_its_kind() {
    let events = [
        (
            PluginEvent::SessionStart {
                reason: SessionStartReason::Amend,
            },
            json!({ "type": "session_start", "reason": "amend" }),
            EventKind::SessionStart,
        ),
        (
            PluginEvent::RunEnd {
                outcome: RunStatus::Error {
                    message: "boom".to_owned(),
                },
            },
            json!({ "type": "run_end", "outcome": { "status": "error", "message": "boom" } }),
            EventKind::RunEnd,
        ),
        (
            PluginEvent::MessageEnd {
                message: Message::user("hi"),
            },
            json!({ "type": "message_end", "message": { "role": "user", "content": [{ "type": "text", "text": "hi" }] } }),
            EventKind::MessageEnd,
        ),
        (
            PluginEvent::TurnStart,
            json!({ "type": "turn_start" }),
            EventKind::TurnStart,
        ),
    ];

    for (event, wire, kind) in events {
        assert_eq!(serde_json::to_value(&event).unwrap(), wire);
        assert_eq!(serde_json::from_value::<PluginEvent>(wire).unwrap(), event);
        assert_eq!(event.kind(), kind);
    }
}
