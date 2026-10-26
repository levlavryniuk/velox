//! `/new` and `/resume`: the open session changes under a Core that is idle.

#![cfg(test)]

use velox_engine::{ModelRef, SessionError, SwitchError};
use velox_protocol::{Message, ThinkingLevel};
use velox_test_fakes::{Harness, collect};

fn fake(model: &str) -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: model.to_owned(),
    }
}

/// Answers `prompt` with "ok" and returns the messages the request carried.
async fn exchange(harness: &mut Harness, prompt: &str) -> Vec<Message> {
    let events = harness.submit(prompt).unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("ok");
    pending.finish();
    collect(events).await;
    sent
}

#[tokio::test]
async fn a_new_session_starts_empty_and_the_old_one_stays_listed() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first").await;

    harness.core().new_session().await.unwrap();

    assert_eq!(harness.core().history().await, []);
    assert_eq!(
        exchange(&mut harness, "second").await,
        [Message::user("second")],
        "the model does not see the old conversation"
    );
    let listed = harness.core().sessions().await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|info| (info.preview.as_str(), info.message_count, info.locked))
            .collect::<Vec<_>>(),
        [("first", 2, false)],
        "the open session is not offered, the old one is"
    );
}

#[tokio::test]
async fn resuming_brings_back_the_conversation_the_model_and_the_level() {
    let mut harness = Harness::new().await;
    harness
        .core()
        .set_model(&fake("fake-2"), Some(ThinkingLevel::High))
        .await
        .unwrap();
    exchange(&mut harness, "first").await;
    harness.core().new_session().await.unwrap();
    harness
        .core()
        .set_model(&fake("fake-1"), None)
        .await
        .unwrap();
    exchange(&mut harness, "elsewhere").await;
    let earlier = harness.core().sessions().await.unwrap().remove(0);

    let warnings = harness.core().resume(&earlier.id).await.unwrap();

    assert_eq!(warnings, Vec::<String>::new());
    let selection = harness.core().selection();
    assert_eq!(
        (selection.model, selection.level),
        (fake("fake-2"), ThinkingLevel::High)
    );
    assert_eq!(harness.core().history().await.len(), 2);
    let sent = exchange(&mut harness, "again").await;
    assert_eq!(sent.first(), Some(&Message::user("first")));
    assert_eq!(sent.last(), Some(&Message::user("again")));
}

#[tokio::test]
async fn the_conversation_left_by_resuming_can_be_resumed_again() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first").await;
    harness.core().new_session().await.unwrap();
    exchange(&mut harness, "second").await;
    let first = harness.core().sessions().await.unwrap().remove(0);

    harness.core().resume(&first.id).await.unwrap();

    let back = harness.core().sessions().await.unwrap();
    assert_eq!(
        back.iter()
            .map(|info| info.preview.as_str())
            .collect::<Vec<_>>(),
        ["second"]
    );
}

#[tokio::test]
async fn a_session_another_process_has_open_is_marked_and_cannot_be_resumed() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first").await;
    harness.core().new_session().await.unwrap();
    let first = harness.core().sessions().await.unwrap().remove(0);
    let _held_elsewhere = harness.session_store().open(&first.id).unwrap();

    let listed = harness.core().sessions().await.unwrap();
    let error = harness.core().resume(&first.id).await.unwrap_err();

    assert!(listed[0].locked);
    assert!(
        matches!(error, SwitchError::Session(SessionError::Locked { .. })),
        "{error}"
    );
    assert_eq!(
        harness.core().history().await,
        [],
        "still in the new session"
    );
}

#[tokio::test]
async fn a_session_that_does_not_exist_is_refused() {
    let harness = Harness::new().await;

    let error = harness.core().resume("nope").await.unwrap_err();

    assert!(
        matches!(error, SwitchError::Session(SessionError::NotFound { .. })),
        "{error}"
    );
}

#[tokio::test]
async fn the_session_cannot_change_under_a_run() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let new = harness.core().new_session().await;
    let resume = harness.core().resume("anything").await;
    pending.finish();
    collect(events).await;

    assert!(matches!(new, Err(SwitchError::Busy)));
    assert!(matches!(resume, Err(SwitchError::Busy)));
    assert_eq!(harness.core().history().await.len(), 2, "the run's session");
}
