//! The Core's retry policy and failure handling, through the Front-end seam, on a paused clock.
//!
//! The harness config tries a request up to 3 times, waiting 1s, then 2s between tries, and never
//! more than 10s.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_engine::{Event, RunError, RunOutcome};
use velox_protocol::{AssistantMessage, ProviderError, ProviderErrorKind, StopReason};
use velox_test_fakes::{Harness, assistant_messages, collect};

fn overloaded() -> ProviderError {
    ProviderError::new(ProviderErrorKind::Overloaded, "busy")
}

/// The assistant messages and the run's outcome.
fn outcome(events: &[Event]) -> (Vec<&AssistantMessage>, &RunOutcome) {
    let Some(Event::RunEnd(outcome)) = events.last() else {
        panic!("a run ends with RunEnd, got {events:?}");
    };
    (assistant_messages(events), outcome)
}

#[tokio::test(start_paused = true)]
async fn a_failure_before_any_content_is_retried_with_backoff_until_it_succeeds() {
    let mut harness = Harness::new().await;
    let started = Instant::now();

    let events = harness.submit("hi").unwrap();
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(overloaded());
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(overloaded());
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("finally");
    pending.finish();
    let events = collect(events).await;

    assert_eq!(started.elapsed(), Duration::from_secs(1 + 2));
    let (answers, outcome) = outcome(&events);
    assert_eq!(outcome, &RunOutcome::Completed);
    assert_eq!(answers.len(), 1, "failed attempts leave nothing behind");
    assert_eq!(answers[0].text(), "finally");
}

#[tokio::test(start_paused = true)]
async fn the_wait_the_provider_asked_for_replaces_the_backoff() {
    let mut harness = Harness::new().await;
    let started = Instant::now();

    let events = harness.submit("hi").unwrap();
    harness.provider.next_request().await.unwrap().fail(
        ProviderError::new(ProviderErrorKind::RateLimit, "slow down")
            .with_retry_after(Duration::from_secs(7)),
    );
    let pending = harness.provider.next_request().await.unwrap();
    pending.finish();
    collect(events).await;

    assert_eq!(started.elapsed(), Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_is_not_retryable_ends_the_run_at_once() {
    let mut harness = Harness::new().await;
    let started = Instant::now();

    let events = harness.submit("hi").unwrap();
    let error = ProviderError::new(ProviderErrorKind::InvalidRequest, "bad");
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(error.clone());
    let events = collect(events).await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(harness.provider.recorded().await.len(), 1);
    let (_, outcome) = outcome(&events);
    assert_eq!(outcome, &RunOutcome::Failed(RunError::Provider(error)));
}

#[tokio::test(start_paused = true)]
async fn the_run_fails_when_the_attempts_run_out_and_the_failure_is_kept_as_an_error_message() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    for _ in 0..3 {
        harness
            .provider
            .next_request()
            .await
            .unwrap()
            .fail(overloaded());
    }
    let events = collect(events).await;

    assert_eq!(harness.provider.recorded().await.len(), 3);
    let (answers, outcome) = outcome(&events);
    assert_eq!(
        outcome,
        &RunOutcome::Failed(RunError::Provider(overloaded()))
    );
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].stop_reason, StopReason::Error);
    assert_eq!(answers[0].content, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_failure_after_content_began_is_not_retried_and_keeps_the_partial_answer() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("half an ans");
    pending.fail(overloaded());
    let events = collect(events).await;

    assert_eq!(harness.provider.recorded().await.len(), 1);
    let (answers, outcome) = outcome(&events);
    assert!(matches!(outcome, RunOutcome::Failed(_)));
    assert_eq!(answers[0].text(), "half an ans");
    assert_eq!(answers[0].stop_reason, StopReason::Error);
    let lines = harness.session_lines();
    let saved = lines.last().unwrap();
    assert_eq!(saved["message"]["stop_reason"], "error");
}

#[tokio::test(start_paused = true)]
async fn tool_calls_of_a_failed_response_are_answered_so_the_transcript_stays_valid() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("c1", "echo", json!({"text": "x"}));
    pending.fail(overloaded());
    collect(events).await;

    let lines = harness.session_lines();
    let result = lines.last().unwrap();
    assert_eq!(result["message"]["role"], "tool_result");
    assert_eq!(result["message"]["call_id"], "c1");
    assert_eq!(result["message"]["is_error"], true);
    assert_eq!(
        harness.tool_log.entries(),
        Vec::<String>::new(),
        "the call never ran"
    );
}

#[tokio::test(start_paused = true)]
async fn context_overflow_ends_the_run_with_a_hint_to_start_a_new_session() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let error = ProviderError::new(ProviderErrorKind::ContextOverflow, "too long");
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(error.clone());
    let events = collect(events).await;

    assert_eq!(harness.provider.recorded().await.len(), 1);
    let (_, outcome) = outcome(&events);
    let RunOutcome::Failed(failure) = outcome else {
        panic!("expected a failed run, got {outcome:?}");
    };
    assert_eq!(failure, &RunError::ContextOverflow(error));
    assert!(
        failure.to_string().contains("start a new session"),
        "{failure}"
    );
}
