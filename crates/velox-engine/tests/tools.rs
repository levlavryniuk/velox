//! The tool loop through the Front-end seam: turns, groups, barriers, results in call order.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_engine::{Event, RunOutcome, ToolDisplay, UiEvent};
use velox_protocol::{
    AssistantBlock, ContentBlock, DialogKind, ExecutionMode, Message, NotifyLevel, StyledLine,
    ToolCall, ToolOutput, ToolResult,
};
use velox_test_fakes::{Harness, collect, describe, plain, read_plugin, silent_display};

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
            ("deaf", ExecutionMode::Parallel),
            ("fail", ExecutionMode::Parallel),
            ("chatty", ExecutionMode::Parallel),
            ("flood", ExecutionMode::Parallel),
            ("spend", ExecutionMode::Parallel),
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
            let Event::ToolProgress { id, output, .. } = event else {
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

/// The call, stage and rendered lines of an event about a tool call.
fn tool_event(event: &Event) -> Option<(&str, &'static str, &Option<Vec<StyledLine>>)> {
    if let Event::ToolStart { call, display } = event {
        return Some((&call.id, "start", display));
    }
    if let Event::ToolProgress { id, display, .. } = event {
        return Some((id, "progress", display));
    }
    if let Event::ToolEnd { id, display, .. } = event {
        return Some((id, "end", display));
    }
    None
}

#[tokio::test]
async fn events_carry_the_lines_the_tools_plugin_renders() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[
            ("c", "chatty", json!({})),
            ("e", "echo", json!({ "text": "hi" })),
        ],
    )
    .await;
    model_answers(&mut harness, "ok").await;
    let events = collect(events).await;

    let rendered = |lines: &Option<Vec<StyledLine>>| lines.as_deref().map(plain);
    let seen: Vec<_> = events
        .iter()
        .filter_map(tool_event)
        .map(|(id, stage, display)| (id, stage, rendered(display)))
        .collect();
    let lines = |text: &str| Some(vec![text.to_owned()]);
    // The two calls run side by side, so only the order within each is fixed.
    let of = |call: &str| {
        seen.iter()
            .filter(|(id, ..)| *id == call)
            .map(|(_, stage, display)| (*stage, display.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        of("c"),
        [
            ("start", lines("chatty (rendered by the tool)")),
            ("progress", lines("partial: step 1")),
            ("progress", lines("partial: step 2")),
            ("end", lines("final: done")),
        ]
    );
    assert_eq!(of("e"), [("start", None), ("end", None)]);
}

#[tokio::test]
async fn a_tool_that_floods_progress_is_reported_at_a_bounded_pace() {
    let mut harness = Harness::new().await;

    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("f", "flood", json!({}))]).await;
    model_answers(&mut harness, "ok").await;
    let events = collect(events).await;

    let updates: Vec<_> = events
        .iter()
        .filter_map(|event| {
            let Event::ToolProgress { output, .. } = event else {
                return None;
            };
            Some(output.content.clone())
        })
        .collect();
    // The tool reports 30 times in about 300ms; the Core passes on one per 100ms.
    assert!((2..=5).contains(&updates.len()), "{updates:?}");
    assert_eq!(
        updates.first(),
        Some(&vec![ContentBlock::text("update 1")]),
        "the first update is not held back"
    );
    assert_ne!(
        updates.last(),
        Some(&vec![ContentBlock::text("update 2")]),
        "later updates replace the ones skipped"
    );
}

#[tokio::test]
async fn a_resumed_sessions_tool_calls_are_rendered_in_one_go() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    model_calls(
        &mut harness,
        &[
            ("c", "chatty", json!({})),
            ("e", "echo", json!({ "text": "hi" })),
            ("gone", "no-such-tool", json!({})),
        ],
    )
    .await;
    model_answers(&mut harness, "ok").await;
    collect(events).await;
    let history = harness.provider.recorded().await[1].messages.clone();

    let displays = harness.core().tool_displays(&history).await;

    let chatty = &displays["c"];
    assert!(chatty.call.is_some() && chatty.result.is_some());
    assert_eq!(displays["e"], ToolDisplay::default());
    assert!(!displays.contains_key("gone"), "a tool that is not loaded");
}

/// A Core with a plugin `quiet`, whose `read` tool works but whose `display` never answers, and
/// whose hooks (display included) get two seconds.
async fn harness_with_a_silent_renderer() -> Harness {
    Harness::with_configured_plugins(vec![(
        "quiet",
        "hook_timeout = \"2s\"\n",
        silent_display(read_plugin("quiet")),
    )])
    .await
}

fn tool_displays_in(events: &[Event]) -> Vec<&Option<Vec<StyledLine>>> {
    events
        .iter()
        .filter_map(tool_event)
        .map(|(_, _, display)| display)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_plugin_that_never_renders_delays_a_call_by_at_most_its_hook_timeout() {
    let mut harness = harness_with_a_silent_renderer().await;
    let started = Instant::now();

    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("r", "read", json!({}))]).await;
    model_answers(&mut harness, "done").await;
    let events = collect(events).await;

    assert_eq!(started.elapsed(), Duration::from_secs(2));
    assert_eq!(tool_displays_in(&events), [&None, &None]);
    let (_, result) = tool_results(&events)[0];
    assert_eq!(text(result), "ok", "the tool itself still runs");
}

#[tokio::test(start_paused = true)]
async fn the_user_is_warned_once_and_later_calls_are_drawn_without_waiting() {
    let mut harness = harness_with_a_silent_renderer().await;
    let started = Instant::now();

    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("a", "read", json!({}))]).await;
    model_calls(&mut harness, &[("b", "read", json!({}))]).await;
    model_answers(&mut harness, "done").await;
    let events = collect(events).await;

    let warnings: Vec<_> = events
        .iter()
        .map(describe)
        .filter(|line| line.starts_with("warning"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`quiet`"), "{warnings:?}");
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2),
        "only the first call waited"
    );
    assert_eq!(tool_results(&events).len(), 2, "both calls ran");
}

#[tokio::test(start_paused = true)]
async fn a_resumed_sessions_calls_are_drawn_by_default_when_the_plugin_never_renders() {
    let mut harness = harness_with_a_silent_renderer().await;
    let events = harness.submit("go").unwrap();
    model_calls(&mut harness, &[("r", "read", json!({}))]).await;
    model_answers(&mut harness, "done").await;
    collect(events).await;
    let history = harness.provider.recorded().await[1].messages.clone();
    let harness = harness.resumed().await;
    let mut ui = harness.core().take_ui(&DialogKind::ALL).unwrap();
    let asked_at = Instant::now();

    let displays = harness.core().tool_displays(&history).await;

    assert_eq!(asked_at.elapsed(), Duration::from_secs(2));
    assert_eq!(displays["r"], ToolDisplay::default());
    let Some(UiEvent::Notify { level, text, .. }) = ui.try_next() else {
        panic!("the user was not told");
    };
    assert_eq!(level, NotifyLevel::Warning);
    assert!(text.contains("`quiet`"), "{text}");
    assert!(ui.try_next().is_none(), "told once");
}
