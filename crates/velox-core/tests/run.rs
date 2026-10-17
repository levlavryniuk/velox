//! A run through the Front-end seam: submit, provider request, events, final message.

#![cfg(test)]

use velox_core::{Event, RunError, RunOutcome, SubmitError};
use velox_protocol::{
    AssistantBlock, Message, ProviderError, ProviderErrorKind, ProviderEvent, StopReason,
    ThinkingLevel, Usage,
};
use velox_test_fakes::{Harness, collect};

#[tokio::test]
async fn a_submitted_prompt_reaches_the_provider_and_the_answer_streams_back() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let request = pending.request();
    assert_eq!(request.model, "fake-1");
    assert_eq!(request.system, "");
    assert_eq!(request.messages, vec![Message::user("hi")]);
    assert_eq!(request.thinking, ThinkingLevel::Off);

    pending.text("Hel");
    pending.text("lo");
    pending.finish();
    let events = collect(events).await;

    let Some(Event::MessageEnd(Message::Assistant(answer))) = events.get(events.len() - 2) else {
        panic!("expected the assistant message before RunEnd, got {events:?}");
    };
    assert_eq!(answer.text(), "Hello");
    assert_eq!(answer.stop_reason, StopReason::Stop);
    assert_eq!(answer.origin.provider, "fake");
    assert_eq!(answer.origin.model, "fake-1");

    assert_eq!(
        events.iter().map(kind).collect::<Vec<_>>(),
        [
            "run_start",
            "user",
            "text_delta Hel",
            "text_delta lo",
            "assistant",
            "run_end completed",
        ]
    );
}

#[tokio::test]
async fn deltas_merge_into_ordered_blocks_and_the_last_usage_wins() {
    let mut harness = Harness::new().await;

    let events = harness.submit("think").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.push(ProviderEvent::ThinkingDelta {
        text: "hm".to_owned(),
    });
    pending.push(ProviderEvent::ThinkingDelta {
        text: "m".to_owned(),
    });
    pending.text("a");
    pending.push(ProviderEvent::Usage(Usage {
        input: 1,
        output: 1,
    }));
    pending.text("b");
    pending.push(ProviderEvent::Usage(Usage {
        input: 7,
        output: 9,
    }));
    pending.push(ProviderEvent::Done {
        stop_reason: StopReason::Length,
    });
    pending.end_without_done();
    let events = collect(events).await;

    let answer = events
        .iter()
        .find_map(|event| match event {
            Event::MessageEnd(Message::Assistant(answer)) => Some(answer),
            Event::RunStart
            | Event::TextDelta { .. }
            | Event::ThinkingDelta { .. }
            | Event::MessageEnd(Message::User { .. })
            | Event::RunEnd(_) => None,
        })
        .unwrap();
    assert_eq!(
        answer.content,
        vec![
            AssistantBlock::Thinking {
                text: "hmm".to_owned()
            },
            AssistantBlock::Text {
                text: "ab".to_owned()
            },
        ]
    );
    assert_eq!(
        answer.usage,
        Some(Usage {
            input: 7,
            output: 9
        })
    );
    assert_eq!(answer.stop_reason, StopReason::Length);
}

#[tokio::test]
async fn a_provider_failure_ends_the_run_in_error() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("partial");
    let error = ProviderError::new(ProviderErrorKind::Overloaded, "try later");
    pending.fail(error.clone());
    let events = collect(events).await;

    assert_eq!(
        events.last(),
        Some(&Event::RunEnd(RunOutcome::Failed(RunError::Provider(
            error
        ))))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::MessageEnd(Message::Assistant(_)))),
        "a failed run produces no assistant message: {events:?}"
    );
}

#[tokio::test]
async fn a_stream_that_ends_without_done_is_an_error() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("cut off");
    pending.end_without_done();
    let events = collect(events).await;

    assert_eq!(
        events.last(),
        Some(&Event::RunEnd(RunOutcome::Failed(
            RunError::IncompleteStream
        )))
    );
}

#[tokio::test]
async fn only_one_run_exists_at_a_time() {
    let mut harness = Harness::new().await;

    let first = harness.submit("one").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    assert!(matches!(harness.submit("two"), Err(SubmitError::Busy)));

    pending.finish();
    collect(first).await;

    let second = harness.submit("three").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.finish();
    collect(second).await;
    assert_eq!(harness.provider.recorded().await.len(), 2);
}

fn kind(event: &Event) -> String {
    match event {
        Event::RunStart => "run_start".to_owned(),
        Event::TextDelta { text } => format!("text_delta {text}"),
        Event::ThinkingDelta { text } => format!("thinking_delta {text}"),
        Event::MessageEnd(Message::User { .. }) => "user".to_owned(),
        Event::MessageEnd(Message::Assistant(_)) => "assistant".to_owned(),
        Event::RunEnd(RunOutcome::Completed) => "run_end completed".to_owned(),
        Event::RunEnd(RunOutcome::Failed(_)) => "run_end failed".to_owned(),
    }
}
