//! How messages look on the wire, and how a user message carries its images.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{
    AssistantBlock, ContentBlock, CostRates, CostTier, Image, Message, Modality, Model, ModelCost,
    ProviderEvent, TextWithImages, ToolCall, ToolOutput, ToolResult, Usage,
};

fn image(byte: u8) -> Image {
    Image { data: vec![byte] }
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::text(text)
}

#[test]
fn a_user_message_holds_content_blocks_like_a_tool_result() {
    let wire = serde_json::to_value(Message::user("hi")).unwrap();

    assert_eq!(
        wire,
        json!({ "role": "user", "content": [{ "type": "text", "text": "hi" }] })
    );
    assert_eq!(
        serde_json::from_value::<Message>(wire).unwrap(),
        Message::user("hi")
    );
}

#[test]
fn each_image_follows_its_token_and_comes_back_under_the_same_number() {
    let written = TextWithImages::new("compare [image 1] with [image 2]")
        .with_image(1, image(1))
        .with_image(2, image(2));

    let blocks = written.to_blocks();

    assert_eq!(
        blocks,
        [
            text("compare [image 1]"),
            ContentBlock::Image(image(1)),
            text(" with [image 2]"),
            ContentBlock::Image(image(2)),
        ]
    );
    assert_eq!(TextWithImages::from_blocks(&blocks), written);
}

#[test]
fn images_go_in_the_order_their_tokens_are_written() {
    let written = TextWithImages::new("[image 2] before [image 1].")
        .with_image(1, image(1))
        .with_image(2, image(2));

    let blocks = written.to_blocks();

    assert_eq!(
        blocks,
        [
            text("[image 2]"),
            ContentBlock::Image(image(2)),
            text(" before [image 1]"),
            ContentBlock::Image(image(1)),
            text("."),
        ]
    );
    assert_eq!(TextWithImages::from_blocks(&blocks), written);
}

#[test]
fn a_repeated_token_sends_its_image_once_after_the_first() {
    let written = TextWithImages::new("[image 1] and [image 1] again").with_image(1, image(1));

    let blocks = written.to_blocks();

    assert_eq!(
        blocks,
        [
            text("[image 1]"),
            ContentBlock::Image(image(1)),
            text(" and [image 1] again"),
        ]
    );
    assert_eq!(TextWithImages::from_blocks(&blocks), written);
}

#[test]
fn a_token_with_no_image_is_plain_text_and_an_image_with_no_token_is_dropped() {
    let written = TextWithImages::new("see [image 5], [image ], [image x], [image +2], [image 2")
        .with_image(2, image(2));

    let blocks = written.to_blocks();

    assert_eq!(
        blocks,
        [text(
            "see [image 5], [image ], [image x], [image +2], [image 2"
        )]
    );
    assert_eq!(
        TextWithImages::from_blocks(&blocks),
        TextWithImages::new("see [image 5], [image ], [image x], [image +2], [image 2")
    );
}

#[test]
fn text_without_images_is_one_text_block_even_when_empty() {
    assert_eq!(TextWithImages::new("").to_blocks(), [text("")]);
    assert_eq!(
        Message::user("hi"),
        Message::User {
            content: vec![text("hi")]
        }
    );
}

#[test]
fn an_image_that_no_token_introduces_gets_a_fresh_one() {
    let blocks = [
        text("[image 3]"),
        ContentBlock::Image(image(3)),
        ContentBlock::Image(image(9)),
        text(" end"),
    ];

    assert_eq!(
        TextWithImages::from_blocks(&blocks),
        TextWithImages::new("[image 3][image 4] end")
            .with_image(3, image(3))
            .with_image(4, image(9))
    );
}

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

#[test]
fn a_message_joined_to_another_renumbers_its_images_after_the_first_one_s() {
    let first = TextWithImages::new("one [image 1] and [image 3]")
        .with_image(1, image(1))
        .with_image(3, image(3));
    let second = TextWithImages::new("[image 2] then [image 1] and [image 7]")
        .with_image(1, image(11))
        .with_image(2, image(12));

    let joined = first.followed_by("\n\n", second);

    assert_eq!(
        joined.text,
        "one [image 1] and [image 3]\n\n[image 5] then [image 4] and [image 7]"
    );
    let numbers: Vec<_> = joined.images.keys().copied().collect();
    assert_eq!(numbers, [1, 3, 4, 5]);
    assert_eq!(joined.images.get(&4), Some(&image(11)));
    assert_eq!(joined.images.get(&5), Some(&image(12)));
}

#[test]
fn an_image_whose_token_was_deleted_is_dropped_and_the_others_stay() {
    let written = TextWithImages::new("only [image 2] is left")
        .with_image(1, image(1))
        .with_image(2, image(2));

    let kept = written.without_orphans();

    assert_eq!(kept.images.keys().copied().collect::<Vec<_>>(), [2]);
    assert!(!kept.is_empty());
    assert!(TextWithImages::default().is_empty());
}
