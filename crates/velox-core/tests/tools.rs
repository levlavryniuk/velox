//! The tool loop through the Front-end seam: turns, groups, barriers, results in call order.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_core::{Event, RunOutcome};
use velox_protocol::{
    AssistantBlock, ContentBlock, ExecutionMode, Message, ToolCall, ToolOutput, ToolResult,
};
use velox_test_fakes::{Harness, collect, describe};

/// Answers the harness's next provider request with tool calls.
async fn model_calls(harness: &mut Harness, calls: &[(&str, &str, serde_json::Value)]) {
    let pending = harness.provider.next_request().await.unwrap();
    for (id, name, args) in calls {
        pending.tool_call(id, name, args.clone());
    }
    pending.finish_tool_use();
}

/// Answers the harness's next provider request with `text` and stops.
async fn model_answers(harness: &mut Harness, text: &str) {
    let pending = harness.provider.next_request().await.unwrap();
    pending.text(text);
    pending.finish();
}

fn tool_results(events: &[Event]) -> Vec<(&str, &ToolResult)> {
    events
        .iter()
        .filter_map(|event| {
            let Event::MessageEnd(Message::ToolResult { call_id, result }) = event else {
                return None;
            };
            Some((call_id.as_str(), result))
        })
        .collect()
}

fn text(result: &ToolResult) -> String {
    result.text()
}

#[tokio::test]
async fn a_tool_call_runs_and_its_result_goes_back_to_the_model() {
    let mut harness = Harness::new().await;

    let events = harness.submit("say hi through a tool").unwrap();
    model_calls(&mut harness, &[("c1", "echo", json!({ "text": "hi" }))]).await;
    model_answers(&mut harness, "done").await;
    let events = collect(events).await;

    assert_eq!(
        events.iter().map(describe).collect::<Vec<_>>(),
        [
            "run_start",
            "user",
            "assistant",
            "tool_start c1",
            "tool_end c1",
            "tool_result c1",
            "text_delta done",
            "assistant",
            "run_end completed",
        ]
    );
    let requests = harness.provider.recorded().await;
    assert_eq!(requests.len(), 2);
    let second = &requests[1].messages;
    let Some(Message::Assistant(assistant)) = second.get(1) else {
        panic!("the second request replays the tool-calling message: {second:?}");
    };
    assert_eq!(
        assistant.content,
        [AssistantBlock::ToolCall(ToolCall {
            id: "c1".to_owned(),
            name: "echo".to_owned(),
            args: json!({ "text": "hi" }),
        })]
    );
    assert_eq!(
        second.get(2),
        Some(&Message::ToolResult {
            call_id: "c1".to_owned(),
            result: ToolResult::success(ToolOutput::text("hi")),
        })
    );
}

#[tokio::test]
async fn the_model_is_offered_every_loaded_tool() {
    let mut harness = Harness::new().await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let tools: Vec<_> = pending
        .request()
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.mode))
        .collect();
    pending.finish();
    collect(events).await;

    assert_eq!(
        tools,
        [
            ("echo", ExecutionMode::Parallel),
            ("slow", ExecutionMode::Parallel),
            ("barrier", ExecutionMode::Sequential),
            ("fail", ExecutionMode::Parallel),
            ("chatty", ExecutionMode::Parallel),
        ]
    );
}

#[tokio::test]
async fn the_run_keeps_taking_turns_while_the_model_calls_tools() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("a", "echo", json!({ "text": "1" }))]).await;
    model_calls(&mut harness, &[("b", "echo", json!({ "text": "2" }))]).await;
    model_answers(&mut harness, "end").await;
    let events = collect(events).await;

    assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Completed)));
    assert_eq!(harness.provider.recorded().await.len(), 3);
    assert_eq!(
        tool_results(&events)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_parallel_group_runs_concurrently_and_results_stay_in_call_order() {
    let mut harness = Harness::new().await;
    let started = Instant::now();

    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[
            ("a", "slow", json!({ "label": "a", "ms": 300 })),
            ("b", "slow", json!({ "label": "b", "ms": 100 })),
        ],
    )
    .await;
    model_answers(&mut harness, "done").await;
    let events = collect(events).await;

    assert_eq!(started.elapsed(), Duration::from_millis(300));
    assert_eq!(
        harness.tool_log.entries(),
        ["start a", "start b", "end b", "end a"]
    );
    let described: Vec<_> = events.iter().map(describe).collect();
    assert_eq!(
        &described[3..9],
        [
            "tool_start a",
            "tool_start b",
            "tool_end b",
            "tool_end a",
            "tool_result a",
            "tool_result b",
        ],
        "calls end in completion order, results are appended in call order"
    );
}

#[tokio::test(start_paused = true)]
async fn a_sequential_call_is_a_barrier_that_runs_alone() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[
            ("a", "slow", json!({ "label": "a", "ms": 200 })),
            ("b", "slow", json!({ "label": "b", "ms": 100 })),
            ("c", "barrier", json!({ "label": "c", "ms": 100 })),
            ("d", "slow", json!({ "label": "d", "ms": 100 })),
            ("e", "barrier", json!({ "label": "e", "ms": 100 })),
        ],
    )
    .await;
    model_answers(&mut harness, "done").await;
    let events = collect(events).await;

    assert_eq!(
        harness.tool_log.entries(),
        [
            "start a", "start b", "end b", "end a", "start c", "end c", "start d", "end d",
            "start e", "end e",
        ]
    );
    assert_eq!(
        tool_results(&events)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        ["a", "b", "c", "d", "e"]
    );
}

#[tokio::test]
async fn invalid_arguments_and_unknown_tools_become_error_results_without_running() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[
            ("wrong_type", "echo", json!({ "text": 5 })),
            ("missing", "slow", json!({ "label": "x" })),
            ("ghost", "teleport", json!({})),
            ("not_an_object", "echo", json!("{\"text\": \"cut off")),
        ],
    )
    .await;
    model_answers(&mut harness, "sorry").await;
    let events = collect(events).await;

    let results = tool_results(&events);
    assert!(results.iter().all(|(_, result)| result.is_error));
    assert!(
        text(results[0].1).starts_with("invalid arguments for `echo`: /text:"),
        "{}",
        text(results[0].1)
    );
    assert!(
        text(results[1].1).contains("\"ms\" is a required property"),
        "{}",
        text(results[1].1)
    );
    assert_eq!(text(results[2].1), "unknown tool `teleport`");
    assert!(text(results[3].1).starts_with("invalid arguments for `echo`"));
    assert_eq!(harness.tool_log.entries(), Vec::<String>::new());
    assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Completed)));
    let described: Vec<_> = events.iter().map(describe).collect();
    assert!(
        described.contains(&"tool_start ghost".to_owned())
            && described.contains(&"tool_end ghost".to_owned()),
        "rejected calls still announce themselves: {described:?}"
    );
}

#[tokio::test]
async fn a_failing_tool_is_an_error_result_and_the_run_goes_on() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[("f", "fail", json!({ "message": "disk on fire" }))],
    )
    .await;
    model_answers(&mut harness, "recovered").await;
    let events = collect(events).await;

    let results = tool_results(&events);
    assert_eq!(
        results,
        [("f", &ToolResult::error("disk on fire"))],
        "the model reads the tool's own message"
    );
    assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Completed)));
}

#[tokio::test]
async fn tool_progress_is_reported_between_start_and_end() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("p", "chatty", json!({}))]).await;
    model_answers(&mut harness, "ok").await;
    let events = collect(events).await;

    let progress: Vec<_> = events
        .iter()
        .filter_map(|event| {
            let Event::ToolProgress { id, output } = event else {
                return None;
            };
            Some((id.as_str(), output.content.clone()))
        })
        .collect();
    assert_eq!(
        progress,
        [
            ("p", vec![ContentBlock::text("step 1")]),
            ("p", vec![ContentBlock::text("step 2")]),
        ]
    );
    let described: Vec<_> = events.iter().map(describe).collect();
    assert_eq!(
        &described[3..7],
        [
            "tool_start p",
            "tool_progress p",
            "tool_progress p",
            "tool_end p",
        ]
    );
}
