//! Thinking blocks carry their provider's opaque data through the Core, into the session file
//! and back out in later requests.

#![cfg(test)]

use serde_json::json;
use velox_engine::Event;
use velox_protocol::{AssistantBlock, AssistantMessage, Message, ProviderEvent};
use velox_test_fakes::{Harness, collect};

fn thinking(text: &str, provider_data: Option<serde_json::Value>) -> AssistantBlock {
    AssistantBlock::Thinking {
        text: text.to_owned(),
        provider_data,
    }
}

/// The assistant messages of a run, in order.
fn answers(events: &[Event]) -> Vec<&AssistantMessage> {
    events
        .iter()
        .filter_map(|event| {
            let Event::MessageEnd(Message::Assistant(answer)) = event else {
                return None;
            };
            Some(answer)
        })
        .collect()
}

#[tokio::test]
async fn provider_data_lands_on_the_block_it_closes() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.thinking("hm");
    pending.thinking("m");
    pending.thinking_end(json!({ "signature": "sig-1" }));
    pending.text("answer");
    pending.finish();
    let events = collect(events).await;

    assert_eq!(
        answers(&events)[0].content,
        [
            thinking("hmm", Some(json!({ "signature": "sig-1" }))),
            AssistantBlock::Text {
                text: "answer".to_owned()
            },
        ]
    );
}

#[tokio::test]
async fn a_closed_block_is_not_extended_by_the_next_thinking() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think twice").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.thinking("one");
    pending.thinking_end(json!("sig-1"));
    pending.thinking("two");
    pending.push(ProviderEvent::ThinkingEnd {
        provider_data: None,
    });
    pending.thinking("three");
    pending.text("t");
    pending.thinking("four");
    pending.finish();
    let events = collect(events).await;

    assert_eq!(
        answers(&events)[0].content,
        [
            thinking("one", Some(json!("sig-1"))),
            thinking("two", None),
            thinking("three", None),
            AssistantBlock::Text {
                text: "t".to_owned()
            },
            thinking("four", None),
        ]
    );
}

#[tokio::test]
async fn a_redacted_block_is_an_empty_block_with_its_data() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.thinking_end(json!({ "redacted": "opaque" }));
    pending.text("answer");
    pending.finish();
    let events = collect(events).await;

    assert_eq!(
        answers(&events)[0].content[0],
        thinking("", Some(json!({ "redacted": "opaque" })))
    );
}

#[tokio::test]
async fn ending_a_block_that_does_not_exist_and_has_no_data_keeps_nothing() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.push(ProviderEvent::ThinkingEnd {
        provider_data: None,
    });
    pending.text("answer");
    pending.finish();
    let events = collect(events).await;

    assert_eq!(
        answers(&events)[0].content,
        [AssistantBlock::Text {
            text: "answer".to_owned()
        }]
    );
}

#[tokio::test]
async fn provider_data_is_persisted_and_comes_back_in_the_next_request() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think, then use a tool").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.thinking("plan");
    pending.thinking_end(json!({ "signature": "sig-1" }));
    pending.tool_call("c1", "echo", json!({ "text": "x" }));
    pending.finish_tool_use();
    let second = harness.provider.next_request().await.unwrap();
    let replayed = second.request().messages.clone();
    second.finish();
    collect(events).await;

    let Some(Message::Assistant(first)) = replayed.get(1) else {
        panic!("the second request does not replay the first answer: {replayed:?}");
    };
    assert_eq!(
        first.content[0],
        thinking("plan", Some(json!({ "signature": "sig-1" })))
    );
    assert_eq!(
        harness.session_lines()[3]["message"]["content"][0],
        json!({ "type": "thinking", "text": "plan", "provider_data": { "signature": "sig-1" } })
    );
}

#[tokio::test]
async fn a_block_without_provider_data_is_stored_without_the_field() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.thinking("plain");
    pending.finish();
    collect(events).await;

    assert_eq!(
        harness.session_lines()[3]["message"]["content"][0],
        json!({ "type": "thinking", "text": "plain" })
    );
}
