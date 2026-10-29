//! Switching the model and the thinking level: applied at the next request, kept in the session.

#![cfg(test)]

use serde_json::json;
use velox_engine::{ModelRef, SelectError};
use velox_protocol::ThinkingLevel;
use velox_test_fakes::{Harness, collect};

fn fake(model: &str) -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: model.to_owned(),
    }
}

/// Runs one prompt to the end and returns the model and level its request carried.
async fn model_and_level_of_next_run(harness: &mut Harness) -> (String, ThinkingLevel) {
    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let request = (pending.request().model.clone(), pending.request().thinking);
    pending.finish();
    collect(events).await;
    request
}

#[tokio::test]
async fn the_picker_lists_every_model_of_every_provider_in_order() {
    let harness = Harness::new().await;

    let listed: Vec<String> = harness
        .core()
        .models()
        .into_iter()
        .map(|choice| choice.reference.to_string())
        .collect();

    assert_eq!(listed, ["fake/fake-1", "fake/fake-2"]);
}

#[tokio::test]
async fn a_new_model_and_level_apply_to_the_next_request() {
    let mut harness = Harness::new().await;
    assert_eq!(
        model_and_level_of_next_run(&mut harness).await,
        ("fake-1".to_owned(), ThinkingLevel::Off)
    );

    harness
        .core()
        .set_model(&fake("fake-2"), Some(ThinkingLevel::High))
        .await
        .unwrap();

    assert_eq!(harness.core().model().unwrap().id, "fake-2");
    assert_eq!(
        model_and_level_of_next_run(&mut harness).await,
        ("fake-2".to_owned(), ThinkingLevel::High)
    );
}

#[tokio::test]
async fn the_change_is_written_to_the_session_before_the_messages_it_applies_to() {
    let mut harness = Harness::new().await;
    model_and_level_of_next_run(&mut harness).await;
    harness
        .core()
        .set_model(&fake("fake-2"), Some(ThinkingLevel::Low))
        .await
        .unwrap();
    model_and_level_of_next_run(&mut harness).await;

    let changes: Vec<_> = harness
        .session_lines()
        .into_iter()
        .filter(|line| line["type"] == "model_change")
        .collect();

    assert_eq!(
        changes,
        [
            json!({"type": "model_change", "provider": "fake", "model": "fake-1", "level": "off"}),
            json!({"type": "model_change", "provider": "fake", "model": "fake-2", "level": "low"}),
        ]
    );
}

#[tokio::test]
async fn a_change_during_a_run_applies_to_its_next_request() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    first.tool_call("a", "slow", json!({ "label": "a", "ms": 50 }));
    first.finish_tool_use();

    harness
        .core()
        .set_model(&fake("fake-2"), None)
        .await
        .unwrap();
    let second = harness.provider.next_request().await.unwrap();
    second.finish();
    collect(events).await;

    assert_eq!(first.request().model, "fake-1");
    assert_eq!(second.request().model, "fake-2");
}

#[tokio::test]
async fn a_level_the_model_does_not_support_becomes_the_nearest_one_it_does() {
    let harness = Harness::new().await;
    let core = harness.core();

    core.set_thinking(ThinkingLevel::High);
    assert_eq!(
        core.selection().level,
        ThinkingLevel::Off,
        "fake-1 does not reason"
    );
    core.set_model(&fake("fake-2"), Some(ThinkingLevel::Medium))
        .await
        .unwrap();
    assert_eq!(
        core.selection().level,
        ThinkingLevel::Low,
        "fake-2 has no medium; low and high are equally near, and a tie goes down"
    );
    core.set_thinking(ThinkingLevel::Xhigh);
    assert_eq!(core.selection().level, ThinkingLevel::High);
}

#[tokio::test]
async fn a_model_no_provider_offers_is_refused_and_nothing_changes() {
    let harness = Harness::new().await;

    let error = harness
        .core()
        .set_model(&fake("fake-9"), None)
        .await
        .unwrap_err();

    assert!(matches!(error, SelectError::Unknown { .. }), "{error}");
    assert_eq!(harness.core().selection().model, fake("fake-1"));
}
