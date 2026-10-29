//! A run through the Front-end seam: submit, provider request, events, final message.

#![cfg(test)]

use velox_engine::{Event, RunError, RunOutcome, SubmitError};
use velox_protocol::{
    AssistantBlock, Message, ProviderError, ProviderErrorKind, ProviderEvent, StopReason,
    ThinkingLevel, Usage,
};
use velox_test_fakes::{Harness, assistant_messages, collect, describe};

#[tokio::test]
async fn a_submitted_prompt_reaches_the_provider_and_the_answer_streams_back() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let request = pending.request();
    assert_eq!(request.model, "fake-1");
    assert!(request.system.starts_with("You are velox"));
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
        events.iter().map(describe).collect::<Vec<_>>(),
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
        ..Usage::default()
    }));
    pending.text("b");
    pending.push(ProviderEvent::Usage(Usage {
        input: 7,
        output: 9,
        ..Usage::default()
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
            | Event::Warning { .. }
            | Event::TextDelta { .. }
            | Event::ThinkingDelta { .. }
            | Event::MessageEnd(
                Message::User { .. } | Message::AgentNotice { .. } | Message::ToolResult { .. },
            )
            | Event::ToolStart { .. }
            | Event::ToolProgress { .. }
            | Event::ToolEnd { .. }
            | Event::RunEnd(_) => None,
        })
        .unwrap();
    assert_eq!(
        answer.content,
        vec![
            AssistantBlock::Thinking {
                text: "hmm".to_owned(),
                provider_data: None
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
            output: 9,
            ..Usage::default()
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
    let error = ProviderError::new(ProviderErrorKind::InvalidRequest, "bad");
    pending.fail(error.clone());
    let events = collect(events).await;

    assert_eq!(
        events.last(),
        Some(&Event::RunEnd(RunOutcome::Failed(RunError::Provider(
            error
        ))))
    );
    let [kept] = assistant_messages(&events)[..] else {
        panic!("the partial answer is kept, got {events:?}");
    };
    assert_eq!(kept.text(), "partial");
    assert_eq!(kept.stop_reason, StopReason::Error);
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
