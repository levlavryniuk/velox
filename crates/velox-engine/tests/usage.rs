//! Usage and its cost cross the seam as the provider reports them, are stored on the assistant
//! message and survive a resume. The Core prices nothing itself.

#![cfg(test)]

use serde_json::json;
use velox_engine::Event;
use velox_protocol::{Cost, Message, ProviderEvent, Usage};
use velox_test_fakes::{Harness, collect};

fn usage() -> Usage {
    Usage {
        input: 1_000_000,
        output: 500_000,
        cache_read: 2_000_000,
        cache_write: 10,
        cache_write_1h: Some(20),
        reasoning: Some(100_000),
        cost: None,
    }
}

fn cost() -> Cost {
    Cost {
        input: 1.0,
        output: 1.0,
        cache_read: 0.25,
        cache_write: 0.0,
    }
}

#[tokio::test]
async fn a_providers_usage_and_cost_are_stored_on_the_assistant_message() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.usage(usage());
    pending.finish();
    let events = collect(events).await;

    let expected = Usage {
        cost: Some(cost()),
        ..usage()
    };
    let Some(Event::MessageEnd(Message::Assistant(answer))) = events
        .iter()
        .find(|event| matches!(event, Event::MessageEnd(Message::Assistant(_))))
    else {
        panic!("no assistant message: {events:?}");
    };
    assert_eq!(answer.usage, Some(expected));
    assert_eq!(
        harness.session_lines()[3]["message"]["usage"],
        json!({
            "input": 1_000_000,
            "output": 500_000,
            "cache_read": 2_000_000,
            "cache_write": 10,
            "cache_write_1h": 20,
            "reasoning": 100_000,
            "cost": { "input": 1.0, "output": 1.0, "cache_read": 0.25, "cache_write": 0.0 },
        })
    );
}

#[tokio::test]
async fn the_core_does_not_price_usage_the_provider_left_unpriced() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.push(ProviderEvent::Usage(usage()));
    pending.finish();
    collect(events).await;

    assert_eq!(
        harness.session_lines()[3]["message"]["usage"].get("cost"),
        None
    );
}

#[tokio::test]
async fn usage_with_its_cost_is_replayed_after_a_resume() {
    let mut harness = Harness::new().await;
    let events = harness.submit("first").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.usage(usage());
    pending.finish();
    collect(events).await;

    let mut harness = harness.resumed().await;
    harness.submit("second").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let Some(Message::Assistant(first)) = pending.request().messages.get(1) else {
        panic!("the first answer was not replayed");
    };
    assert_eq!(
        first.usage,
        Some(Usage {
            cost: Some(cost()),
            ..usage()
        })
    );
}

#[tokio::test]
async fn a_tool_results_usage_is_stored_and_survives_a_resume() {
    let mut harness = Harness::new().await;
    let events = harness.submit("spend").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("s", "spend", json!({}));
    pending.finish_tool_use();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    let mut harness = harness.resumed().await;
    harness.submit("again").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let Some(Message::ToolResult { result, .. }) = pending.request().messages.get(2) else {
        panic!("the tool result was not replayed");
    };
    assert_eq!(result.usage, Some(velox_test_fakes::SPENT));
}
