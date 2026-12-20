//! A run through the Front-end seam is persisted, and a resumed Core continues it.

#![cfg(test)]

use serde_json::json;
use velox_engine::Event;
use velox_protocol::{Message, ProviderError, ProviderErrorKind};
use velox_test_fakes::{Harness, collect, describe};

/// The session lines as `type` or `type:role`, in file order.
fn shape(harness: &Harness) -> Vec<String> {
    harness
        .session_lines()
        .iter()
        .map(|line| match line["type"].as_str().unwrap() {
            "message" => format!("message:{}", line["message"]["role"].as_str().unwrap()),
            other => other.to_owned(),
        })
        .collect()
}

#[tokio::test]
async fn a_run_writes_the_model_then_each_message_as_it_completes() {
    let mut harness = Harness::new().await;
    assert!(harness.session_lines().is_empty(), "lazy until first input");

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("c1", "echo", json!({"text": "x"}));
    pending.finish_tool_use();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("done");
    pending.finish();
    let described: Vec<_> = collect(events).await.iter().map(describe).collect();

    assert_eq!(
        shape(&harness),
        [
            "session",
            "model_change",
            "message:user",
            "message:assistant",
            "message:tool_result",
            "message:assistant",
        ],
        "{described:?}"
    );
    let mut lines = harness.session_lines();
    let written = lines[1].as_object_mut().unwrap().remove("timestamp");
    assert!(written.is_some_and(|written| written.is_string()));
    assert_eq!(
        lines[1],
        json!({"type": "model_change", "provider": "fake", "model": "fake-1", "level": "off"})
    );
    assert_eq!(
        lines[2]["message"],
        json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})
    );
}

#[tokio::test]
async fn a_resumed_core_sends_the_earlier_conversation_with_the_next_prompt() {
    let mut harness = Harness::new().await;
    let events = harness.submit("first").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("one");
    pending.finish();
    let first_answer = collect(events).await;
    let Some(Event::MessageEnd(Message::Assistant(first_answer))) = first_answer
        .iter()
        .find(|event| matches!(event, Event::MessageEnd(Message::Assistant(_))))
    else {
        panic!("no assistant message");
    };
    let first_answer = Message::Assistant(first_answer.clone());

    let mut harness = harness.resumed().await;
    let events = harness.submit("second").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    assert_eq!(
        pending.request().messages,
        [
            Message::user("first"),
            first_answer,
            Message::user("second")
        ]
    );
    pending.finish();
    collect(events).await;

    assert_eq!(
        shape(&harness),
        [
            "session",
            "model_change",
            "message:user",
            "message:assistant",
            "message:user",
            "message:assistant",
        ],
        "an unchanged model is not written again"
    );
}

#[tokio::test]
async fn a_failed_run_keeps_what_completed_before_the_failure() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.fail(ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        "later",
    ));
    collect(events).await;

    assert_eq!(
        shape(&harness),
        [
            "session",
            "model_change",
            "message:user",
            "message:assistant"
        ],
        "the failed request leaves an assistant message marked as an error"
    );
}

#[tokio::test]
async fn the_session_file_is_private_to_the_user() {
    let mut harness = Harness::new().await;

    let events = harness.submit("my .env holds a key").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("noted");
    pending.finish();
    collect(events).await;

    let file = harness.session_file().unwrap();
    let cwd_dir = file.parent().unwrap();
    assert_eq!(mode_of(&file), 0o600);
    assert_eq!(mode_of(cwd_dir), 0o700);
    assert_eq!(mode_of(cwd_dir.parent().unwrap()), 0o700);
}

fn mode_of(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}
