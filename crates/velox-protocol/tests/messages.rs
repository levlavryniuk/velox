//! How the tool-related messages look on the wire.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{AssistantBlock, Message, ProviderEvent, ToolCall, ToolOutput, ToolResult};

#[test]
fn a_tool_result_message_is_flat_and_round_trips() {
    let message = Message::ToolResult {
        call_id: "c1".to_owned(),
        result: ToolResult::success(ToolOutput::text("hi").with_details(json!({ "n": 1 }))),
    };

    let wire = serde_json::to_value(&message).unwrap();

    assert_eq!(
        wire,
        json!({
            "role": "tool_result",
            "call_id": "c1",
            "content": [{ "type": "text", "text": "hi" }],
            "details": { "n": 1 },
            "is_error": false,
        })
    );
    assert_eq!(serde_json::from_value::<Message>(wire).unwrap(), message);
}

#[test]
fn a_tool_call_sits_next_to_its_tag_in_blocks_and_events() {
    let call = ToolCall {
        id: "c1".to_owned(),
        name: "read".to_owned(),
        args: json!({ "path": "a" }),
    };
    let expected =
        json!({ "type": "tool_call", "id": "c1", "name": "read", "args": { "path": "a" } });

    let block = serde_json::to_value(AssistantBlock::ToolCall(call.clone())).unwrap();
    let event = serde_json::to_value(ProviderEvent::ToolCall(call)).unwrap();

    assert_eq!(block, expected);
    assert_eq!(event, expected);
}

#[test]
fn a_result_without_details_reads_them_as_null() {
    let result: ToolResult =
        serde_json::from_value(json!({ "content": [], "is_error": true })).unwrap();

    assert_eq!(result.details, serde_json::Value::Null);
}
