//! Agent notices: what a plugin leaves for the model is taken at a boundary of a run, never
//! starts one, never skips a tool call, and is dropped when a session starts.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use velox_engine::{Cancel, Config};
use velox_protocol::Message;
use velox_test_fakes::{
    CALLS_ID, Harness, calls_plugin, check_transcript, collect, describe_all, tool_results, until,
};

fn notice(plugin: &str, text: &str) -> Message {
    Message::AgentNotice {
        plugin: plugin.to_owned(),
        text: text.to_owned(),
    }
}

async fn harness() -> Harness {
    Harness::with_plugins(vec![(CALLS_ID, calls_plugin())]).await
}

async fn leave_notice(harness: &Harness, text: &str) {
    harness
        .core()
        .run_command("notice", text, &Cancel::new())
        .await
        .unwrap();
}

/// What the first request of the next run sends, answered with `ok`.
async fn first_request_of(harness: &mut Harness, input: &str) -> Vec<Message> {
    let events = harness.submit(input).unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("ok");
    pending.finish();
    collect(events).await;
    sent
}

#[tokio::test]
async fn a_notice_left_while_idle_starts_no_run_and_goes_out_right_after_the_next_input() {
    let mut harness = harness().await;

    leave_notice(&harness, "a file changed").await;

    let started = tokio::time::timeout(
        Duration::from_millis(200),
        harness.core().next_started_run(),
    )
    .await;
    assert!(started.is_err(), "a notice never starts a run");
    assert_eq!(
        first_request_of(&mut harness, "go").await,
        [Message::user("go"), notice(CALLS_ID, "a file changed")]
    );
}

#[tokio::test]
async fn a_notice_left_during_a_run_is_in_the_next_request_and_skips_no_tool_call() {
    let mut harness = harness().await;
    let events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.tool_call(
        "n",
        "core_call",
        json!({ "request": { "call": "notify_agent", "text": "heads up" } }),
    );
    first.tool_call("a", "barrier", json!({ "label": "a", "ms": 1 }));
    first.tool_call("b", "barrier", json!({ "label": "b", "ms": 1 }));
    first.finish_tool_use();
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.text("done");
    second.finish();
    let events = describe_all(&collect(events).await);

    assert_eq!(
        tool_results(&sent)
            .iter()
            .map(|(_, is_error, _)| *is_error)
            .collect::<Vec<_>>(),
        [false, false, false],
        "no pending call was skipped"
    );
    assert_eq!(sent.last(), Some(&notice(CALLS_ID, "heads up")));
    assert!(events.contains(&"agent_notice".to_owned()), "{events:?}");
    check_transcript(&harness.session_messages()).unwrap();
}

#[tokio::test]
async fn a_notice_waiting_when_the_final_answer_arrives_goes_out_with_the_next_run() {
    let mut harness = harness().await;
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.text("done");
    until(&mut events, "text_delta done").await;

    leave_notice(&harness, "too late for this one").await;
    first.finish();
    let events = collect(events).await;

    assert_eq!(
        describe_all(&events).last().map(String::as_str),
        Some("run_end completed"),
        "the run still ends, with no request for the notice"
    );
    assert_eq!(
        first_request_of(&mut harness, "again").await,
        [
            Message::user("go"),
            harness.session_messages()[1].clone(),
            Message::user("again"),
            notice(CALLS_ID, "too late for this one"),
        ]
    );
}

#[tokio::test]
async fn a_notice_not_yet_taken_is_dropped_by_a_new_session() {
    let mut harness = harness().await;
    leave_notice(&harness, "about the old session").await;

    harness.core().new_session().await.unwrap();

    assert_eq!(
        first_request_of(&mut harness, "one").await,
        [Message::user("one")]
    );
}

#[tokio::test]
async fn a_notice_not_yet_taken_is_dropped_by_an_amend() {
    let mut harness = harness().await;
    first_request_of(&mut harness, "one").await;
    leave_notice(&harness, "about the old turns").await;

    let amended = harness.core().amend(0, "one, edited").await.unwrap();
    let sent = harness.provider.next_request().await.unwrap();
    assert_eq!(sent.request().messages, [Message::user("one, edited")]);
    sent.finish();
    collect(amended.events).await;
}

#[tokio::test]
async fn a_notice_not_yet_taken_is_dropped_by_a_reload() {
    let mut harness = harness().await;
    leave_notice(&harness, "about the old plugins").await;
    let config = format!(
        "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"{CALLS_ID}\"\n"
    );

    harness.core().reload(config_of(&config)).await.unwrap();

    assert_eq!(
        first_request_of(&mut harness, "one").await,
        [Message::user("one")]
    );
}

fn config_of(source: &str) -> Config {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

#[tokio::test]
async fn a_notice_that_was_taken_is_stored_and_survives_resume() {
    let mut harness = harness().await;
    leave_notice(&harness, "remember this").await;
    first_request_of(&mut harness, "go").await;

    let harness = harness.resumed().await;

    assert_eq!(
        harness.core().history().await[..2],
        [Message::user("go"), notice(CALLS_ID, "remember this")]
    );
}

#[tokio::test]
async fn amending_drops_a_stored_notice_with_the_turns_after_the_edited_message() {
    let mut harness = harness().await;
    first_request_of(&mut harness, "one").await;
    leave_notice(&harness, "about turn two").await;
    first_request_of(&mut harness, "two").await;
    assert!(
        harness
            .session_messages()
            .contains(&notice(CALLS_ID, "about turn two"))
    );

    let amended = harness.core().amend(1, "two, edited").await.unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(amended.events).await;

    assert!(
        !harness
            .session_messages()
            .contains(&notice(CALLS_ID, "about turn two"))
    );
}
