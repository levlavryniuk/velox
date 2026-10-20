//! Aborting a run through the Front-end seam: it stops at once and leaves a valid transcript.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use velox_core::{Event, Events, RunOutcome};
use velox_protocol::{Message, ProviderError, ProviderErrorKind, StopReason};
use velox_test_fakes::{Harness, assistant_messages, check_transcript, collect, describe};

/// Receives events until one is described as `wanted`.
async fn until(events: &mut Events, wanted: &str) {
    while let Some(event) = events.recv().await {
        if describe(&event) == wanted {
            return;
        }
    }
    panic!("the run ended before `{wanted}`");
}

fn described(events: &[Event]) -> Vec<String> {
    events.iter().map(describe).collect()
}

/// The tool results of the session's file as `(call id, is_error, text)`.
fn session_results(harness: &Harness) -> Vec<(String, bool, String)> {
    harness
        .session_messages()
        .into_iter()
        .filter_map(|message| match message {
            Message::ToolResult { call_id, result } => {
                let text = result.text();
                Some((call_id, result.is_error, text))
            }
            Message::User { .. } | Message::Assistant(_) => None,
        })
        .collect()
}

#[tokio::test]
async fn aborting_mid_stream_keeps_the_partial_answer_and_drops_the_steers() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("half an ans");
    until(&mut events, "text_delta half an ans").await;

    harness.core().steer("never mind").unwrap();
    harness.core().abort();
    let events = collect(events).await;

    assert_eq!(described(&events), ["assistant", "run_end aborted"]);
    let [kept] = assistant_messages(&events)[..] else {
        panic!("the partial answer is kept: {events:?}");
    };
    assert_eq!(kept.text(), "half an ans");
    assert_eq!(kept.stop_reason, StopReason::Aborted);
    let messages = harness.session_messages();
    assert_eq!(messages.len(), 2, "the steer was discarded: {messages:?}");
    check_transcript(&messages).unwrap();
    assert_eq!(
        harness.provider.recorded().await.len(),
        1,
        "no more requests"
    );
}

#[tokio::test]
async fn a_tool_call_the_model_finished_before_the_abort_is_answered_but_never_runs() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("a", "echo", json!({ "text": "a" }));
    pending.text("and then");
    until(&mut events, "text_delta and then").await;

    harness.core().abort();
    collect(events).await;

    assert_eq!(
        session_results(&harness),
        [("a".to_owned(), true, "aborted".to_owned())]
    );
    check_transcript(&harness.session_messages()).unwrap();
}

#[tokio::test]
async fn aborting_cancels_the_running_tools_and_waits_for_them() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    for label in ["a", "b"] {
        pending.tool_call(label, "slow", json!({ "label": label, "ms": 60_000 }));
    }
    pending.finish_tool_use();
    until(&mut events, "tool_start b").await;

    harness.core().abort();
    let events = collect(events).await;

    let mut log = harness.tool_log.entries();
    log.sort();
    assert_eq!(log, ["cancelled a", "cancelled b", "start a", "start b"]);
    assert_eq!(described(&events).last().unwrap(), "run_end aborted");
    assert_eq!(
        session_results(&harness),
        [
            ("a".to_owned(), true, "cancelled".to_owned()),
            ("b".to_owned(), true, "cancelled".to_owned())
        ]
    );
    check_transcript(&harness.session_messages()).unwrap();
    assert_eq!(
        harness.provider.recorded().await.len(),
        1,
        "no more requests"
    );
}

#[tokio::test]
async fn the_groups_after_an_aborted_one_never_start_and_are_answered() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("a", "barrier", json!({ "label": "a", "ms": 60_000 }));
    pending.tool_call("b", "barrier", json!({ "label": "b", "ms": 1 }));
    pending.finish_tool_use();
    until(&mut events, "tool_start a").await;

    harness.core().abort();
    let events = collect(events).await;

    assert_eq!(harness.tool_log.entries(), ["start a", "cancelled a"]);
    assert_eq!(
        session_results(&harness),
        [
            ("a".to_owned(), true, "cancelled".to_owned()),
            ("b".to_owned(), true, "aborted".to_owned())
        ]
    );
    assert!(
        described(&events).contains(&"tool_end b".to_owned()),
        "a call that never ran still ends, so a Front-end can close its card"
    );
}

#[tokio::test(start_paused = true)]
async fn a_tool_that_ignores_the_cancellation_is_given_up_on() {
    let mut harness = Harness::new().await;
    let mut events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("a", "deaf", json!({}));
    pending.finish_tool_use();
    until(&mut events, "tool_start a").await;

    harness.core().abort();
    let events = collect(events).await;

    assert_eq!(described(&events).last().unwrap(), "run_end aborted");
    assert_eq!(
        session_results(&harness),
        [(
            "a".to_owned(),
            true,
            "aborted: the tool did not stop when asked".to_owned()
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn aborting_while_waiting_to_retry_ends_the_run_at_once() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.fail(
        ProviderError::new(ProviderErrorKind::Overloaded, "busy")
            .with_retry_after(Duration::from_secs(3600)),
    );
    // The retry waits; nothing else happens until it is over.
    tokio::time::sleep(Duration::from_secs(1)).await;

    harness.core().abort();
    let events = collect(events).await;

    assert_eq!(described(&events).last().unwrap(), "run_end aborted");
    assert_eq!(harness.provider.recorded().await.len(), 1, "never retried");
}

#[tokio::test]
async fn aborting_with_no_run_does_nothing() {
    let mut harness = Harness::new().await;
    harness.core().abort();

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    let events = collect(events).await;

    assert_eq!(described(&events).last().unwrap(), "run_end completed");
}

#[tokio::test]
async fn an_aborted_run_frees_the_core_for_the_next_one() {
    let mut harness = Harness::new().await;
    let events = harness.submit("one").unwrap();
    harness.provider.next_request().await.unwrap();
    harness.core().abort();
    let events = collect(events).await;
    assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Aborted)));

    let next = harness.submit("two").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.finish();
    collect(next).await;

    assert!(
        matches!(
            sent[..],
            [
                Message::User { .. },
                Message::Assistant(_),
                Message::User { .. }
            ]
        ),
        "the next run continues the conversation the abort left: {sent:?}"
    );
}
