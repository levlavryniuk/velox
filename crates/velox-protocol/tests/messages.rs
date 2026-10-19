//! How the tool-related messages look on the wire.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{
    AssistantBlock, CostRates, CostTier, Message, Modality, Model, ModelCost, ProviderEvent,
    ToolCall, ToolOutput, ToolResult, Usage,
};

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

#[test]
fn thinking_provider_data_rides_on_blocks_and_on_the_event_that_ends_them() {
    let data = json!({ "signature": "sig" });
    let block = AssistantBlock::Thinking {
        text: "hm".to_owned(),
        provider_data: Some(data.clone()),
    };
    let event = ProviderEvent::ThinkingEnd {
        provider_data: Some(data.clone()),
    };

    let block_wire = serde_json::to_value(&block).unwrap();
    let event_wire = serde_json::to_value(&event).unwrap();

    assert_eq!(
        block_wire,
        json!({ "type": "thinking", "text": "hm", "provider_data": data })
    );
    assert_eq!(
        event_wire,
        json!({ "type": "thinking_end", "provider_data": data })
    );
    assert_eq!(
        serde_json::from_value::<AssistantBlock>(block_wire).unwrap(),
        block
    );
    assert_eq!(
        serde_json::from_value::<ProviderEvent>(event_wire).unwrap(),
        event
    );
}

#[test]
fn a_thinking_block_stored_before_provider_data_existed_still_loads() {
    let block: AssistantBlock =
        serde_json::from_value(json!({ "type": "thinking", "text": "old" })).unwrap();

    assert_eq!(
        block,
        AssistantBlock::Thinking {
            text: "old".to_owned(),
            provider_data: None
        }
    );
}

#[test]
fn usage_stored_before_cache_counts_and_cost_existed_still_loads() {
    let usage: Usage = serde_json::from_value(json!({ "input": 3, "output": 4 })).unwrap();

    assert_eq!(
        usage,
        Usage {
            input: 3,
            output: 4,
            ..Usage::default()
        }
    );
}

#[test]
fn a_model_without_prices_serializes_without_the_field_and_one_with_prices_round_trips() {
    let model = |cost| Model {
        id: "m".to_owned(),
        name: "M".to_owned(),
        context_window: 1,
        max_output: 1,
        input: vec![Modality::Text],
        thinking_levels: Vec::new(),
        cost,
    };
    let priced = model(Some(ModelCost {
        rates: CostRates {
            input: 3.0,
            output: 15.0,
            ..CostRates::default()
        },
        tiers: vec![CostTier {
            above_input_tokens: 200_000,
            rates: CostRates {
                input: 6.0,
                output: 22.5,
                ..CostRates::default()
            },
        }],
    }));

    assert_eq!(serde_json::to_value(model(None)).unwrap().get("cost"), None);
    let wire = serde_json::to_value(&priced).unwrap();
    assert_eq!(wire["cost"]["tiers"][0]["above_input_tokens"], 200_000);
    assert_eq!(serde_json::from_value::<Model>(wire).unwrap(), priced);
}
