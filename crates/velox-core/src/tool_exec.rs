//! Running the tool calls of one assistant message.
//!
//! Consecutive `Parallel` calls form a group that runs concurrently; a `Sequential` call is a
//! barrier that runs alone. A call is prepared (looked up and validated) right before its group
//! starts, and results come back in call order whatever order the calls finish in.
//!
//! Each event carries the lines the tool's plugin renders for it. A tool that reports progress
//! faster than [`PROGRESS_INTERVAL`] is reported at that pace, latest output first, so a chatty
//! tool costs the Front-end and the plugin's renderer a bounded amount.

use std::convert::Infallible;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use velox_plugin::{Cancel, ToolCx};
use velox_protocol::{ExecutionMode, Message, ToolCall, ToolOutput, ToolResult};

use crate::event::{Event, send};
use crate::tools::{RegisteredTool, ToolRegistry};

/// The shortest time between two progress events of one call.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Runs `calls` and returns one tool-result message per call, in call order.
pub(crate) async fn execute(
    tools: &ToolRegistry,
    calls: Vec<ToolCall>,
    events: &UnboundedSender<Event>,
) -> Vec<Message> {
    let mut results = Vec::with_capacity(calls.len());
    for group in groups(tools, calls) {
        results.extend(run_group(tools, group, events).await);
    }
    results
}

/// Splits `calls` into groups: a run of parallel calls, or one sequential call.
fn groups(tools: &ToolRegistry, calls: Vec<ToolCall>) -> Vec<Vec<ToolCall>> {
    let mut groups: Vec<Vec<ToolCall>> = Vec::new();
    let mut previous_was_parallel = false;
    for call in calls {
        // An unknown tool has no mode to honour; it fails fast wherever it sits.
        let parallel = tools
            .get(&call.name)
            .is_none_or(|tool| tool.mode() == ExecutionMode::Parallel);
        match groups.last_mut() {
            Some(group) if parallel && previous_was_parallel => group.push(call),
            _ => groups.push(vec![call]),
        }
        previous_was_parallel = parallel;
    }
    groups
}

/// A call that passed preparation, or the reason it did not.
enum Prepared<'a> {
    Ready(ToolCall, &'a RegisteredTool),
    Rejected(ToolCall, String),
}

fn prepare(tools: &ToolRegistry, call: ToolCall) -> Prepared<'_> {
    let Some(tool) = tools.get(&call.name) else {
        let reason = format!("unknown tool `{}`", call.name);
        return Prepared::Rejected(call, reason);
    };
    match tool.validate(&call.args) {
        Ok(()) => Prepared::Ready(call, tool),
        Err(reason) => Prepared::Rejected(call, reason),
    }
}

async fn run_group(
    tools: &ToolRegistry,
    group: Vec<ToolCall>,
    events: &UnboundedSender<Event>,
) -> Vec<Message> {
    let prepared: Vec<Prepared<'_>> = group.into_iter().map(|call| prepare(tools, call)).collect();
    let headers = join_all(prepared.iter().map(|prepared| async move {
        match prepared {
            Prepared::Ready(call, tool) => tool.display_call(call).await,
            Prepared::Rejected(..) => None,
        }
    }))
    .await;
    for (prepared, display) in prepared.iter().zip(headers) {
        let (Prepared::Ready(call, _) | Prepared::Rejected(call, _)) = prepared;
        let call = call.clone();
        send(events, Event::ToolStart { call, display });
    }
    join_all(
        prepared
            .into_iter()
            .map(|prepared| run_prepared(prepared, events)),
    )
    .await
}

async fn run_prepared(prepared: Prepared<'_>, events: &UnboundedSender<Event>) -> Message {
    let (call, result, display) = match prepared {
        Prepared::Ready(call, tool) => {
            let result = call_tool(tool, &call, events).await;
            let display = tool.display_result(&call, &result, false).await;
            (call, result, display)
        }
        Prepared::Rejected(call, reason) => (call, ToolResult::error(reason), None),
    };
    send(
        events,
        Event::ToolEnd {
            id: call.id.clone(),
            result: result.clone(),
            display,
        },
    );
    Message::ToolResult {
        call_id: call.id,
        result,
    }
}

async fn call_tool(
    tool: &RegisteredTool,
    call: &ToolCall,
    events: &UnboundedSender<Event>,
) -> ToolResult {
    let (latest, progress) = watch::channel(None);
    let cx = ToolCx::new(Cancel::new(), move |output| {
        latest.send_replace(Some(output));
    });
    let running = tool.plugin.call_tool(&call.name, call.args.clone(), &cx);
    tokio::select! {
        biased;
        result = running => result,
        never = report_progress(tool, call, progress, events) => match never {},
    }
}

/// Reports the latest progress of `call` as it comes in, at most once per
/// [`PROGRESS_INTERVAL`]. Never finishes: the call's end drops it.
async fn report_progress(
    tool: &RegisteredTool,
    call: &ToolCall,
    mut progress: watch::Receiver<Option<ToolOutput>>,
    events: &UnboundedSender<Event>,
) -> Infallible {
    while progress.changed().await.is_ok() {
        let Some(output) = progress.borrow_and_update().clone() else {
            continue;
        };
        let display = tool
            .display_result(call, &ToolResult::success(output.clone()), true)
            .await;
        send(
            events,
            Event::ToolProgress {
                id: call.id.clone(),
                output,
                display,
            },
        );
        tokio::time::sleep(PROGRESS_INTERVAL).await;
    }
    // The sender lives in the call's context, so the call must have ended.
    std::future::pending().await
}
