//! Plugin events: what plugins that subscribed are told of a session, in order, without the loop
//! ever waiting for them.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{
    EventKind, Message, PluginEvent, RunStatus, SessionEndReason, SessionStartReason,
};
use velox_test_fakes::{
    EventLog, Harness, collect, fragile_observer_plugin, observer_plugin, run_observer_plugin,
    stuck_observer_plugin,
};

const SESSION_START: fn(SessionStartReason) -> PluginEvent =
    |reason| PluginEvent::SessionStart { reason };
const SESSION_END: fn(SessionEndReason) -> PluginEvent =
    |reason| PluginEvent::SessionEnd { reason };

/// Starts a harness with an observer of everything.
async fn observed() -> (Harness, EventLog) {
    let (plugin, log) = observer_plugin("observer");
    (Harness::with_plugins(vec![("observer", plugin)]).await, log)
}

fn is_run_end(event: &PluginEvent) -> bool {
    event.kind() == EventKind::RunEnd
}

#[tokio::test]
async fn a_run_is_told_in_the_order_it_happened() {
    let (mut harness, log) = observed().await;

    let events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.tool_call("c1", "echo", json!({ "text": "hi" }));
    first.finish_tool_use();
    let second = harness.provider.next_request().await.unwrap();
    second.text("done");
    second.finish();
    collect(events).await;

    let told = log.until(is_run_end).await;
    let kinds: Vec<EventKind> = told.iter().map(PluginEvent::kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::SessionStart,
            EventKind::RunStart,
            EventKind::MessageEnd, // the user's
            EventKind::TurnStart,
            EventKind::MessageEnd, // the tool call
            EventKind::ToolStart,
            EventKind::ToolEnd,
            EventKind::MessageEnd, // the tool result
            EventKind::TurnEnd,
            EventKind::TurnStart,
            EventKind::MessageEnd, // the answer
            EventKind::TurnEnd,
            EventKind::RunEnd,
        ]
    );
    assert_eq!(
        told.last(),
        Some(&PluginEvent::RunEnd {
            outcome: RunStatus::Completed
        })
    );
    let Some(PluginEvent::ToolEnd { id, result }) =
        told.iter().find(|e| e.kind() == EventKind::ToolEnd)
    else {
        panic!("the tool ended: {told:?}");
    };
    assert_eq!((id.as_str(), result.text().as_str()), ("c1", "hi"));
}

#[tokio::test]
async fn an_aborted_run_ends_as_aborted() {
    let (mut harness, log) = observed().await;

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().text("par");
    harness.core().abort();
    collect(events).await;

    let told = log.until(is_run_end).await;
    assert_eq!(
        told.last(),
        Some(&PluginEvent::RunEnd {
            outcome: RunStatus::Aborted
        })
    );
}

#[tokio::test]
async fn a_plugin_is_told_only_the_kinds_it_subscribed_to() {
    let (plugin, log) = run_observer_plugin("runs");
    let mut harness = Harness::with_plugins(vec![("runs", plugin)]).await;

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    assert_eq!(
        log.until(is_run_end).await,
        [
            PluginEvent::RunStart,
            PluginEvent::RunEnd {
                outcome: RunStatus::Completed
            }
        ]
    );
}

#[tokio::test]
async fn a_new_session_ends_the_old_and_starts_the_new() {
    let (harness, log) = observed().await;
    harness.core().new_session().await.unwrap();

    let told = log
        .until(|event| *event == SESSION_START(SessionStartReason::New))
        .await;

    assert_eq!(
        told,
        [
            SESSION_START(SessionStartReason::Startup),
            SESSION_END(SessionEndReason::New),
            SESSION_START(SessionStartReason::New),
        ]
    );
}

#[tokio::test]
async fn resuming_ends_the_session_and_starts_the_resumed_one() {
    let (mut harness, log) = observed().await;
    let events = harness.submit("first").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;
    let earlier = harness.core().history().await;
    harness.core().new_session().await.unwrap();
    let saved = harness.core().sessions().await.unwrap();
    assert_eq!(saved.len(), 1, "the first session is saved");

    harness.core().resume(&saved[0].id).await.unwrap();

    let told = log
        .until(|event| *event == SESSION_START(SessionStartReason::Resume))
        .await;
    assert_eq!(
        told.last(),
        Some(&SESSION_START(SessionStartReason::Resume))
    );
    assert_eq!(told[told.len() - 2], SESSION_END(SessionEndReason::Resume));
    assert_eq!(harness.core().history().await, earlier);
}

#[tokio::test]
async fn a_resumed_start_is_told_as_a_resume() {
    let (mut harness, log) = observed().await;
    let events = harness.submit("first").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;
    log.until(is_run_end).await;

    let harness = harness.resumed().await;

    let told = log
        .until(|event| *event == SESSION_START(SessionStartReason::Resume))
        .await;
    assert!(told.contains(&SESSION_START(SessionStartReason::Startup)));
    drop(harness);
}

#[tokio::test]
async fn an_amend_starts_a_session_again_after_the_cut() {
    let (mut harness, log) = observed().await;
    let events = harness.submit("first").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    let amended = harness.core().amend(0, "second").await.unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(amended.events).await;

    let told = log
        .until(|event| {
            matches!(event, PluginEvent::MessageEnd { message: Message::User { text } } if text == "second")
        })
        .await;
    assert_eq!(
        told[told.len() - 3..told.len() - 1],
        [
            SESSION_START(SessionStartReason::Amend),
            PluginEvent::RunStart
        ],
        "the cut comes before the run that starts from the edit"
    );
}

#[tokio::test]
async fn a_reload_ends_the_session_for_the_old_plugins_and_starts_it_for_the_new() {
    let (harness, log) = observed().await;
    let source =
        "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"observer\"\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();

    harness
        .core()
        .reload(velox_engine::Config::load(&path).unwrap())
        .await
        .unwrap();

    let told = log
        .until(|event| *event == SESSION_START(SessionStartReason::Reload))
        .await;
    assert_eq!(told[told.len() - 2], SESSION_END(SessionEndReason::Reload));
}

#[tokio::test]
async fn a_plugin_that_never_finishes_an_event_does_not_hold_the_run_up() {
    let mut harness = Harness::with_plugins(vec![("stuck", stuck_observer_plugin("stuck"))]).await;

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().finish();

    collect(events).await;
    harness.submit("again").unwrap();
}

#[tokio::test]
async fn a_panic_while_handling_an_event_loses_that_event_only() {
    let (fragile, log) = fragile_observer_plugin("fragile");
    let mut harness = Harness::with_plugins(vec![("fragile", fragile)]).await;

    let events = harness.submit("go").unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    let told = log.until(is_run_end).await;
    assert_eq!(
        told[0],
        PluginEvent::RunStart,
        "the session start was the one lost"
    );
}
