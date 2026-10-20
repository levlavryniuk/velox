//! Steering through the Front-end seam: messages typed mid-run join it at the boundaries.

#![cfg(test)]

use serde_json::json;
use velox_core::{Event, Events, SteerError};
use velox_protocol::Message;
use velox_test_fakes::{Harness, check_transcript, collect, describe};

/// Receives events until one is described as `wanted`, and returns the ones before it.
async fn until(events: &mut Events, wanted: &str) -> Vec<String> {
    let mut seen = Vec::new();
    while let Some(event) = events.recv().await {
        let described = describe(&event);
        if described == wanted {
            return seen;
        }
        seen.push(described);
    }
    panic!("the run ended before `{wanted}`: {seen:?}");
}

fn user(text: &str) -> Message {
    Message::user(text)
}

fn described(events: &[Event]) -> Vec<String> {
    events.iter().map(describe).collect()
}

/// The tool results of `messages` as `(call id, is_error, text)`.
fn results(messages: &[Message]) -> Vec<(&str, bool, String)> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult { call_id, result } => {
                Some((call_id.as_str(), result.is_error, result.text()))
            }
            Message::User { .. } | Message::Assistant(_) => None,
        })
        .collect()
}

#[tokio::test]
async fn a_steer_during_the_final_answer_keeps_the_run_going_without_cutting_the_stream() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.text("par");
    until(&mut events, "text_delta par").await;

    harness.core().steer("actually, B").unwrap();
    first.text("tial");
    first.finish();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.text("B it is");
    second.finish();
    let events = collect(events).await;

    assert_eq!(
        described(&events),
        [
            "text_delta tial",
            "assistant",
            "user",
            "text_delta B it is",
            "assistant",
            "run_end completed",
        ]
    );
    let [first_user, Message::Assistant(partial), steer] = &sent[..] else {
        panic!("the next request has the answer and the steer: {sent:?}");
    };
    assert_eq!(first_user, &user("go"));
    assert_eq!(partial.text(), "partial");
    assert_eq!(steer, &user("actually, B"));
    check_transcript(&harness.session_messages()).unwrap();
}

#[tokio::test]
async fn steers_are_taken_together_in_arrival_order_after_the_tool_results() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.tool_call("a", "slow", json!({ "label": "a", "ms": 100 }));
    first.finish_tool_use();
    until(&mut events, "tool_start a").await;

    harness.core().steer("one").unwrap();
    harness.core().steer("two").unwrap();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.finish();
    let events = collect(events).await;

    let tail: Vec<_> = sent.iter().skip(2).collect();
    let [Message::ToolResult { call_id, result }, one, two] = &tail[..] else {
        panic!("the result, then each steer as its own message: {sent:?}");
    };
    assert_eq!((call_id.as_str(), result.is_error), ("a", false));
    assert_eq!((one, two), (&&user("one"), &&user("two")));
    assert_eq!(
        described(&events).iter().filter(|e| *e == "user").count(),
        2,
        "each steer is announced as a message"
    );
    check_transcript(&harness.session_messages()).unwrap();
}

#[tokio::test]
async fn a_steer_skips_the_calls_that_have_not_started() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    for label in ["a", "b", "c"] {
        first.tool_call(label, "barrier", json!({ "label": label, "ms": 100 }));
    }
    first.tool_call("d", "echo", json!({ "text": "d" }));
    first.finish_tool_use();
    until(&mut events, "tool_start a").await;

    harness.core().steer("stop that").unwrap();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.finish();
    let events = collect(events).await;

    assert_eq!(
        results(&sent),
        [
            ("a", false, "a".to_owned()),
            ("b", true, "skipped: user steered".to_owned()),
            ("c", true, "skipped: user steered".to_owned()),
            ("d", true, "skipped: user steered".to_owned()),
        ]
    );
    assert_eq!(sent.last(), Some(&user("stop that")));
    assert_eq!(
        harness.tool_log.entries(),
        ["start a", "end a"],
        "the skipped calls never ran"
    );
    assert!(
        described(&events).contains(&"tool_start d".to_owned()),
        "a skipped call is still announced, so a Front-end can close its card"
    );
    check_transcript(&harness.session_messages()).unwrap();
}

#[tokio::test]
async fn a_steer_does_not_skip_the_calls_of_a_group_that_is_running() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.tool_call("a", "slow", json!({ "label": "a", "ms": 100 }));
    first.tool_call("b", "slow", json!({ "label": "b", "ms": 200 }));
    first.finish_tool_use();
    until(&mut events, "tool_start b").await;

    harness.core().steer("hurry").unwrap();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.finish();
    collect(events).await;

    assert_eq!(
        results(&sent),
        [("a", false, "a".to_owned()), ("b", false, "b".to_owned())]
    );
}

#[tokio::test]
async fn a_steer_that_came_while_the_answer_streamed_waits_for_the_first_group() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.text("let me look");
    until(&mut events, "text_delta let me look").await;
    harness.core().steer("while you are at it").unwrap();
    first.tool_call("a", "echo", json!({ "text": "a" }));
    first.tool_call("b", "barrier", json!({ "label": "b", "ms": 1 }));
    first.finish_tool_use();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.finish();
    collect(events).await;

    assert_eq!(
        results(&sent),
        [
            ("a", false, "a".to_owned()),
            ("b", true, "skipped: user steered".to_owned())
        ],
        "the first group ran; the steer skipped what came after it"
    );
}

#[tokio::test]
async fn a_steer_with_no_run_is_refused() {
    let mut harness = Harness::new().await;
    assert!(matches!(
        harness.core().steer("hello?"),
        Err(SteerError::NotRunning)
    ));

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    assert!(
        matches!(
            harness.core().steer("too late"),
            Err(SteerError::NotRunning)
        ),
        "a finished run takes no steers"
    );
    let steered = harness
        .session_messages()
        .iter()
        .any(|message| message == &user("too late"));
    assert!(!steered);
}
