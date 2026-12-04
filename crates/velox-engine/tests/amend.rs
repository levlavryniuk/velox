//! Amend through the Front-end seam: an earlier user message is edited, everything after it is
//! gone, and the agent runs again from the edit, even when it is in the middle of a run.

#![cfg(test)]

use velox_engine::{AmendError, SessionError, Submission};
use velox_protocol::{Image, Message, TextWithImages};
use velox_test_fakes::{
    Harness, assistant_messages, check_transcript, collect, describe_all, fake_selection, until,
};

fn user(text: &str) -> Message {
    Message::user(text)
}

/// Answers `prompt` with `answer` and returns the messages the request carried.
async fn exchange(harness: &mut Harness, prompt: &str, answer: &str) -> Vec<Message> {
    let events = harness.submit(prompt).unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text(answer);
    pending.finish();
    collect(events).await;
    sent
}

fn texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|message| match message {
            Message::User { .. } => format!("user: {}", message.user_text().unwrap_or_default()),
            Message::Assistant(answer) => format!("assistant: {}", answer.text()),
            Message::AgentNotice { plugin, text } => format!("notice from {plugin}: {text}"),
            Message::ToolResult { call_id, .. } => format!("result: {call_id}"),
        })
        .collect()
}

#[tokio::test]
async fn amending_keeps_what_came_before_and_runs_again_from_the_edit() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;
    exchange(&mut harness, "second", "two").await;
    exchange(&mut harness, "third", "three").await;

    let amended = harness.core().amend(1, "second, better").await.unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("2");
    pending.finish();
    let events = collect(amended.events).await;

    assert_eq!(
        texts(&amended.kept),
        ["user: first", "assistant: one"],
        "what the Front-end replays"
    );
    assert_eq!(
        texts(&sent),
        ["user: first", "assistant: one", "user: second, better"],
        "the model never sees what was discarded"
    );
    assert_eq!(
        describe_all(&events),
        [
            "run_start",
            "user",
            "text_delta 2",
            "assistant",
            "run_end completed"
        ]
    );
    let expected = [
        "user: first",
        "assistant: one",
        "user: second, better",
        "assistant: 2",
    ];
    assert_eq!(texts(&harness.core().history().await), expected);
    assert_eq!(
        texts(&harness.session_messages()),
        expected,
        "the file holds exactly the live conversation"
    );
}

#[tokio::test]
async fn amending_the_first_message_starts_over_from_nothing() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;

    let amended = harness.core().amend(0, "first, again").await.unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.finish();
    collect(amended.events).await;

    assert_eq!(amended.kept, []);
    assert_eq!(sent, [user("first, again")]);
}

#[tokio::test]
async fn an_amend_carries_its_images_and_drops_those_of_the_turns_it_discards() {
    let mut harness = Harness::new().await;
    let image = |byte| Image { data: vec![byte] };
    let with_image = |text: &str, byte| TextWithImages::new(text).with_image(1, image(byte));
    let events = harness
        .core()
        .submit(Submission::new(with_image("old [image 1]", 1)))
        .unwrap();
    harness.provider.next_request().await.unwrap().finish();
    collect(events).await;

    let amended = harness
        .core()
        .amend(0, Submission::new(with_image("new [image 1]", 2)))
        .await
        .unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.finish();
    collect(amended.events).await;

    assert_eq!(sent, [Message::user(with_image("new [image 1]", 2))]);
    assert_eq!(harness.session_messages()[0], sent[0]);
}

#[tokio::test]
async fn amending_in_the_middle_of_a_run_aborts_it_and_discards_the_steers() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;
    let mut old_events = harness.submit("second").unwrap();
    let old_request = harness.provider.next_request().await.unwrap();
    old_request.text("half an ans");
    until(&mut old_events, "text_delta half an ans").await;
    harness.core().steer("never mind").await.unwrap();

    let amended = harness.core().amend(1, "second, better").await.unwrap();

    let old_events = collect(old_events).await;
    assert_eq!(
        describe_all(&old_events),
        ["assistant", "run_end aborted"],
        "the old run is over before the amend returns"
    );
    assert_eq!(
        assistant_messages(&old_events)
            .first()
            .map(|answer| answer.text()),
        Some("half an ans".to_owned())
    );
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("fine");
    pending.finish();
    collect(amended.events).await;
    assert_eq!(
        texts(&sent),
        ["user: first", "assistant: one", "user: second, better"],
        "neither the aborted run nor its steer is left"
    );
    let messages = harness.session_messages();
    assert_eq!(
        texts(&messages),
        [
            "user: first",
            "assistant: one",
            "user: second, better",
            "assistant: fine"
        ]
    );
    check_transcript(&messages).unwrap();
}

#[tokio::test]
async fn amending_a_run_that_is_running_tools_waits_for_them_to_stop() {
    let mut harness = Harness::new().await;
    let mut old_events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call(
        "a",
        "slow",
        serde_json::json!({ "label": "a", "ms": 60_000 }),
    );
    pending.finish_tool_use();
    until(&mut old_events, "tool_start a").await;

    let amended = harness.core().amend(0, "go differently").await.unwrap();

    let pending = harness.provider.next_request().await.unwrap();
    assert_eq!(
        pending.request().messages,
        [user("go differently")],
        "the aborted run's messages are gone, not interleaved"
    );
    pending.finish();
    collect(amended.events).await;
    collect(old_events).await;
    assert_eq!(harness.session_messages().len(), 2);
}

#[tokio::test]
async fn the_edit_runs_on_the_selection_it_was_submitted_with() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;

    let edited = Submission::new("first, again").with_selection(fake_selection(
        "fake-2",
        velox_protocol::ThinkingLevel::High,
    ));
    let amended = harness.core().amend(0, edited).await.unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let used = (pending.request().model.clone(), pending.request().thinking);
    pending.finish();
    collect(amended.events).await;

    assert_eq!(
        used,
        ("fake-2".to_owned(), velox_protocol::ThinkingLevel::High)
    );
}

#[tokio::test]
async fn the_model_in_use_stays_and_is_recorded_again_after_an_amend() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;
    let fake_2 = fake_selection("fake-2", velox_protocol::ThinkingLevel::Off);
    let events = harness
        .submit(Submission::new("second").with_selection(fake_2))
        .unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("two");
    pending.finish();
    collect(events).await;

    let amended = harness.core().amend(0, "first, again").await.unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let model = pending.request().model.clone();
    pending.finish();
    collect(amended.events).await;

    assert_eq!(model, "fake-2", "amending is not a model change");
    let recorded: Vec<_> = harness
        .session_lines()
        .iter()
        .filter(|line| line["type"] == "model_change")
        .map(|line| line["model"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        recorded,
        ["fake-1", "fake-2"],
        "the amended file says fake-2 was in use from the edit on"
    );
}

#[tokio::test]
async fn a_message_that_is_not_there_is_refused_and_nothing_changes() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;

    let error = harness.core().amend(1, "nope").await.unwrap_err();

    assert!(
        matches!(
            error,
            AmendError::Session(SessionError::NoSuchMessage { index: 1, count: 1 })
        ),
        "{error}"
    );
    assert_eq!(harness.core().history().await.len(), 2);
    assert_eq!(harness.session_messages().len(), 2);
}

#[tokio::test]
async fn the_core_is_free_for_the_next_input_when_the_amended_run_ends() {
    let mut harness = Harness::new().await;
    exchange(&mut harness, "first", "one").await;

    let amended = harness.core().amend(0, "first, again").await.unwrap();
    assert!(
        harness.submit("too soon").is_err(),
        "the amended run is a run"
    );
    let pending = harness.provider.next_request().await.unwrap();
    pending.finish();
    collect(amended.events).await;

    exchange(&mut harness, "next", "ok").await;
}
