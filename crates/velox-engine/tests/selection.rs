//! Message-bound selection: a model and thinking level change when a run takes a message that
//! asks for them, never on the Core's own authority, and are kept in the session.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_engine::{Event, ModelRef, RunError, RunOutcome, SelectError, Submission};
use velox_protocol::{Message, ProviderError, ProviderErrorKind, ThinkingLevel};
use velox_test_fakes::{Harness, collect, describe_all, fake_selection, until};

fn fake(model: &str) -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: model.to_owned(),
    }
}

/// What a request carried: its model and thinking level.
type Used = (String, ThinkingLevel);

/// Runs one prompt, carrying `selection` if there is one, to the end and returns what its request
/// carried.
async fn run_once(harness: &mut Harness, submission: Submission) -> Used {
    let events = harness.submit(submission).unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let used = (pending.request().model.clone(), pending.request().thinking);
    pending.finish();
    collect(events).await;
    used
}

fn used(model: &str, level: ThinkingLevel) -> Used {
    (model.to_owned(), level)
}

/// The models the session recorded, in order, as `model@level`.
fn recorded(harness: &Harness) -> Vec<String> {
    harness
        .session_lines()
        .iter()
        .filter(|line| line["type"] == "model_change")
        .map(|line| {
            format!(
                "{}@{}",
                line["model"].as_str().unwrap(),
                line["level"].as_str().unwrap()
            )
        })
        .collect()
}

/// A run that has made its first request, which called a slow tool, so that it is at a boundary
/// the test controls.
async fn run_in_a_tool(harness: &mut Harness) -> (velox_engine::Events, Used) {
    let mut events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    let used = (first.request().model.clone(), first.request().thinking);
    first.tool_call("a", "slow", json!({ "label": "a", "ms": 100 }));
    first.finish_tool_use();
    until(&mut events, "tool_start a").await;
    (events, used)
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
async fn a_message_without_a_selection_runs_on_the_working_one() {
    let mut harness = Harness::new().await;

    let first = run_once(&mut harness, "one".into()).await;
    let second = run_once(&mut harness, "two".into()).await;

    assert_eq!(first, used("fake-1", ThinkingLevel::Off));
    assert_eq!(second, first);
}

#[tokio::test]
async fn a_run_adopts_the_selection_its_message_was_submitted_with() {
    let mut harness = Harness::new().await;

    let selection = fake_selection("fake-2", ThinkingLevel::High);
    let on = run_once(
        &mut harness,
        Submission::new("hi").with_selection(selection.clone()),
    )
    .await;

    assert_eq!(on, used("fake-2", ThinkingLevel::High));
    assert_eq!(
        harness.core().selection(),
        selection,
        "it is now the working one"
    );
    assert_eq!(
        run_once(&mut harness, "again".into()).await,
        on,
        "and the next message goes on with it"
    );
}

#[tokio::test]
async fn the_selection_is_written_to_the_session_before_the_messages_it_applies_to() {
    let mut harness = Harness::new().await;
    run_once(&mut harness, "one".into()).await;
    run_once(
        &mut harness,
        Submission::new("two").with_selection(fake_selection("fake-2", ThinkingLevel::Low)),
    )
    .await;

    assert_eq!(recorded(&harness), ["fake-1@off", "fake-2@low"]);
    let kinds: Vec<_> = harness
        .session_lines()
        .iter()
        .map(|line| line["type"].as_str().unwrap().to_owned())
        .collect();
    let second_change = kinds
        .iter()
        .rposition(|kind| kind == "model_change")
        .unwrap();
    let second_message = kinds.iter().rposition(|kind| kind == "message").unwrap();
    assert!(
        second_change < second_message - 1,
        "the change comes before the user message that asked for it: {kinds:?}"
    );
}

#[tokio::test]
async fn choosing_alone_changes_nothing_so_a_run_keeps_its_model_through_every_turn() {
    let mut harness = Harness::new().await;
    let (events, first) = run_in_a_tool(&mut harness).await;

    let second = harness.provider.next_request().await.unwrap();
    let on_second = (second.request().model.clone(), second.request().thinking);
    second.finish();
    collect(events).await;

    assert_eq!(on_second, first);
    assert_eq!(harness.core().selection().model, fake("fake-1"));
}

#[tokio::test]
async fn a_steer_submitted_with_a_selection_moves_the_run_when_the_run_takes_it() {
    let mut harness = Harness::new().await;
    let (events, first) = run_in_a_tool(&mut harness).await;

    harness
        .core()
        .steer(
            Submission::new("switch").with_selection(fake_selection("fake-2", ThinkingLevel::High)),
        )
        .await
        .unwrap();
    assert_eq!(
        harness.core().selection().model,
        fake("fake-1"),
        "queued, not yet taken: the run is still on the model it had"
    );
    let second = harness.provider.next_request().await.unwrap();
    let on_second = (second.request().model.clone(), second.request().thinking);
    second.finish();
    collect(events).await;

    assert_eq!(first, used("fake-1", ThinkingLevel::Off));
    assert_eq!(on_second, used("fake-2", ThinkingLevel::High));
    assert_eq!(recorded(&harness), ["fake-1@off", "fake-2@high"]);
}

#[tokio::test]
async fn steers_are_taken_together_and_the_latest_selection_governs_the_whole_batch() {
    let mut harness = Harness::new().await;
    let (events, _) = run_in_a_tool(&mut harness).await;

    for (text, level) in [("b", ThinkingLevel::Low), ("c", ThinkingLevel::High)] {
        harness
            .core()
            .steer(Submission::new(text).with_selection(fake_selection("fake-2", level)))
            .await
            .unwrap();
    }
    let second = harness.provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    let on_second = (second.request().model.clone(), second.request().thinking);
    second.finish();
    collect(events).await;

    assert_eq!(
        on_second,
        used("fake-2", ThinkingLevel::High),
        "c's, the latest"
    );
    let tail: Vec<_> = sent.iter().skip(3).collect();
    assert_eq!(
        tail,
        [&Message::user("b"), &Message::user("c")],
        "both messages are in the one turn, in order"
    );
    assert_eq!(recorded(&harness), ["fake-1@off", "fake-2@high"]);
}

#[tokio::test]
async fn a_steer_without_a_selection_leaves_the_one_an_earlier_steer_asked_for() {
    let mut harness = Harness::new().await;
    let (events, _) = run_in_a_tool(&mut harness).await;

    harness
        .core()
        .steer(Submission::new("b").with_selection(fake_selection("fake-2", ThinkingLevel::Low)))
        .await
        .unwrap();
    harness.core().steer("and more").await.unwrap();
    let second = harness.provider.next_request().await.unwrap();
    let on_second = (second.request().model.clone(), second.request().thinking);
    second.finish();
    collect(events).await;

    assert_eq!(on_second, used("fake-2", ThinkingLevel::Low));
}

#[tokio::test]
async fn a_steer_without_a_selection_never_moves_the_run() {
    let mut harness = Harness::new().await;
    let (events, first) = run_in_a_tool(&mut harness).await;

    harness.core().steer("one more thing").await.unwrap();
    let second = harness.provider.next_request().await.unwrap();
    let on_second = (second.request().model.clone(), second.request().thinking);
    second.finish();
    collect(events).await;

    assert_eq!(on_second, first);
}

#[tokio::test(start_paused = true)]
async fn a_retry_keeps_the_selection_its_request_was_made_with() {
    let mut harness = Harness::new().await;
    let started = Instant::now();
    let events = harness.submit("hi").unwrap();
    let failing = harness.provider.next_request().await.unwrap();
    let before = failing.request().model.clone();

    harness
        .core()
        .steer(
            Submission::new("later").with_selection(fake_selection("fake-2", ThinkingLevel::High)),
        )
        .await
        .unwrap();
    failing.fail(ProviderError::new(ProviderErrorKind::Overloaded, "busy"));
    let retried = harness.provider.next_request().await.unwrap();
    let retried_on = (retried.request().model.clone(), retried.request().thinking);
    retried.finish();
    let next = harness.provider.next_request().await.unwrap();
    let steered_on = next.request().model.clone();
    next.finish();
    collect(events).await;

    assert_eq!(started.elapsed(), Duration::from_secs(1));
    assert_eq!(before, "fake-1");
    assert_eq!(
        retried_on,
        used("fake-1", ThinkingLevel::Off),
        "the retry is the same request, whatever was queued meanwhile"
    );
    assert_eq!(
        steered_on, "fake-2",
        "the steer is taken at the boundary after it"
    );
}

#[tokio::test]
async fn a_level_the_model_cannot_run_becomes_the_nearest_one_it_can() {
    let mut harness = Harness::new().await;

    let on_fake_1 = run_once(
        &mut harness,
        Submission::new("a").with_selection(fake_selection("fake-1", ThinkingLevel::High)),
    )
    .await;
    assert_eq!(
        on_fake_1,
        used("fake-1", ThinkingLevel::Off),
        "fake-1 does not reason"
    );
    let on_fake_2 = run_once(
        &mut harness,
        Submission::new("b").with_selection(fake_selection("fake-2", ThinkingLevel::Medium)),
    )
    .await;
    assert_eq!(
        on_fake_2,
        used("fake-2", ThinkingLevel::Low),
        "fake-2 has no medium; low and high are equally near, and a tie goes down"
    );
    let on_top = run_once(
        &mut harness,
        Submission::new("c").with_selection(fake_selection("fake-2", ThinkingLevel::Xhigh)),
    )
    .await;

    assert_eq!(on_top, used("fake-2", ThinkingLevel::High));
    assert_eq!(harness.core().selection().level, ThinkingLevel::High);
}

#[tokio::test]
async fn a_model_no_provider_offers_fails_the_run_and_the_working_selection_stays() {
    let harness = Harness::new().await;

    let events = harness
        .submit(Submission::new("hi").with_selection(fake_selection("fake-9", ThinkingLevel::Off)))
        .unwrap();
    let events = collect(events).await;

    let Some(Event::RunEnd(RunOutcome::Failed(RunError::Model(error)))) = events.last() else {
        panic!("the run fails on the model: {:?}", describe_all(&events));
    };
    assert!(error.contains("fake/fake-9"), "{error}");
    assert_eq!(harness.core().selection().model, fake("fake-1"));
    assert!(
        harness.provider.recorded().await.is_empty(),
        "nothing was requested"
    );
}

#[tokio::test]
async fn a_model_is_checked_before_a_front_end_stages_it() {
    let harness = Harness::new().await;

    assert!(harness.core().check_model(&fake("fake-2")).await.is_ok());
    let error = harness
        .core()
        .check_model(&fake("fake-9"))
        .await
        .unwrap_err();

    assert!(matches!(error, SelectError::Unknown { .. }), "{error}");
}

#[tokio::test]
async fn a_new_session_keeps_the_selection_and_resuming_brings_back_the_one_the_session_used() {
    let mut harness = Harness::new().await;
    run_once(
        &mut harness,
        Submission::new("first").with_selection(fake_selection("fake-2", ThinkingLevel::High)),
    )
    .await;
    harness.core().new_session().await.unwrap();
    assert_eq!(
        harness.core().selection(),
        fake_selection("fake-2", ThinkingLevel::High),
        "/new carries the current selection over"
    );
    run_once(
        &mut harness,
        Submission::new("elsewhere").with_selection(fake_selection("fake-1", ThinkingLevel::Off)),
    )
    .await;
    let earlier = harness.core().sessions().await.unwrap().remove(0);

    harness.core().resume(&earlier.id).await.unwrap();

    assert_eq!(
        harness.core().selection(),
        fake_selection("fake-2", ThinkingLevel::High)
    );
}
