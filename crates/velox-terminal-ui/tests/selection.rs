//! Choosing a model while the agent works: the choice is staged beside the model in use, goes
//! with the next message, and a run only switches when it takes that message.

#![cfg(test)]

mod common;

use std::time::Duration;

use crossterm::event::KeyCode;
use velox_protocol::ThinkingLevel;
use velox_test_fakes::{FakeProviderHandle, Harness};

use common::{Shot, Type, Wait, command, enter, key, options, play, quit, silent};

/// A model that streams for a while, then answers every request that follows with "ok".
async fn streams_for_a_while(provider: &mut FakeProviderHandle) {
    let first = provider.next_request().await.unwrap();
    first.text("working on it");
    tokio::time::sleep(Duration::from_millis(1800)).await;
    first.finish();
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(2), provider.next_request()).await
    {
        request.text("ok");
        request.finish();
    }
}

/// `/model`, then the second model.
fn stage_the_second_model() -> Vec<common::Step> {
    let mut steps = command("/model");
    steps.extend([key(KeyCode::Down), enter(), Wait(100)]);
    steps
}

#[tokio::test]
async fn a_model_chosen_while_the_agent_streams_is_staged_and_the_response_stays_on_its_model() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend(stage_the_second_model());
    steps.push(Shot("staged"));
    steps.extend(command("and then this"));
    steps.push(Shot("queued"));
    steps.extend([Wait(2500), Shot("taken")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, streams_for_a_while).await;

    insta::assert_snapshot!("staged_while_streaming", pictures.of("staged"));
    insta::assert_snapshot!("a_steer_waits_with_its_selection", pictures.of("queued"));
    insta::assert_snapshot!(
        "the_run_took_the_selection_with_the_steer",
        pictures.of("taken")
    );
    let requests = harness.provider.recorded().await;
    let models: Vec<_> = requests
        .iter()
        .map(|request| request.model.as_str())
        .collect();
    assert_eq!(models, ["fake-1", "fake-2"]);
}

#[tokio::test]
async fn a_choice_made_after_submitting_waits_while_the_message_takes_the_one_it_carried() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend(stage_the_second_model());
    steps.extend(command("and then this"));
    steps.extend(command("/model"));
    steps.extend([key(KeyCode::Up), enter(), Wait(100), Shot("restaged")]);
    steps.extend([Wait(2500), Shot("taken")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, streams_for_a_while).await;

    let models: Vec<_> = harness
        .provider
        .recorded()
        .await
        .into_iter()
        .map(|request| request.model)
        .collect();
    assert_eq!(
        models,
        ["fake-1", "fake-2"],
        "the steer took what it carried"
    );
    let taken = pictures.of("taken");
    assert!(
        taken.contains("/work/project · fake/fake-1 (off) ·"),
        "the footer keeps the later choice while the run uses the submitted one: {taken}"
    );
}

#[tokio::test]
async fn choosing_a_model_while_the_agent_works_does_not_submit_steer_or_interrupt() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend(stage_the_second_model());
    steps.extend([Wait(2500), Shot("done")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, streams_for_a_while).await;

    let requests = harness.provider.recorded().await;
    assert_eq!(requests.len(), 1, "no second request: nothing was steered");
    assert_eq!(requests[0].model, "fake-1");
    assert!(
        pictures
            .of("done")
            .contains("/work/project · fake/fake-2 (off) ·"),
        "still staged for the message that has not been sent: {}",
        pictures.of("done")
    );
}

#[tokio::test]
async fn a_choice_made_for_the_next_message_survives_a_new_session() {
    let mut harness = Harness::new().await;
    let mut steps = stage_the_second_model();
    steps.extend(command("/new"));
    steps.push(Shot("fresh"));
    steps.extend(command("hello"));
    steps.extend([Wait(300), Shot("sent")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, streams_for_a_while).await;

    assert!(
        pictures
            .of("fresh")
            .contains("/work/project · fake/fake-2 (off) ·"),
        "{}",
        pictures.of("fresh")
    );
    let requests = harness.provider.recorded().await;
    assert_eq!(requests[0].model, "fake-2");
    assert!(
        !pictures.of("sent").contains("next:"),
        "taken: {}",
        pictures.of("sent")
    );
}

#[tokio::test]
async fn thinking_has_nothing_to_stage_for_a_model_that_does_not_reason() {
    let mut harness = Harness::new().await;
    let mut steps = command("/thinking");
    steps.extend([Type("x"), Shot("typed")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures.of("typed").contains("no thinking levels"),
        "{}",
        pictures.of("typed")
    );
    assert_eq!(harness.core().selection().level, ThinkingLevel::Off);
}
