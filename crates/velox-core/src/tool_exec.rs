//! Running the tool calls of one assistant message.
//!
//! Consecutive `Parallel` calls form a group that runs concurrently; a `Sequential` call is a
//! barrier that runs alone. A call is prepared (looked up and validated) right before its group
//! starts, and results come back in call order whatever order the calls finish in.
//!
//! A running group always finishes. Between groups the run may have been steered or aborted;
//! the groups not yet started are then skipped, each of their calls answered with an error
//! result, so the conversation stays valid for every provider.
//!
//! Each event carries the lines the tool's plugin renders for it. A tool that reports progress
//! faster than [`PROGRESS_INTERVAL`] is reported at that pace, latest output first, so a chatty
//! tool costs the Front-end and the plugin's renderer a bounded amount.

use std::convert::Infallible;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use velox_plugin::ToolCx;
use velox_protocol::{ExecutionMode, Message, ToolCall, ToolOutput, ToolResult};

use crate::control::{Interruption, RunHandle, within_grace};
use crate::event::{Event, send};
use crate::tools::{RegisteredTool, ToolRegistry};

/// The shortest time between two progress events of one call.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// The result of a call that did not stop when the run was aborted.
const DID_NOT_STOP: &str = "aborted: the tool did not stop when asked";

/// Runs `calls` and returns one tool-result message per call, in call order.
pub(crate) async fn execute(
    tools: &ToolRegistry,
    calls: Vec<ToolCall>,
    events: &UnboundedSender<Event>,
    run: &RunHandle,
) -> Vec<Message> {
    let mut results = Vec::with_capacity(calls.len());
    let mut interruption = None;
    for (index, group) in groups(tools, calls).into_iter().enumerate() {
        // A steer is taken after a group, so one that came while the message streamed does not
        // skip the first.
        let pending = if index == 0 {
            run.is_aborted().then_some(Interruption::Aborted)
        } else {
            run.interruption()
        };
        interruption = interruption.or(pending);
        let prepared = group
            .into_iter()
            .map(|call| match interruption {
                Some(why) => Prepared::Rejected(call, why.skipped_call().to_owned()),
                None => prepare(tools, call),
            })
            .collect();
        results.extend(run_group(prepared, events, run).await);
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
    prepared: Vec<Prepared<'_>>,
    events: &UnboundedSender<Event>,
    run: &RunHandle,
) -> Vec<Message> {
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
            .map(|prepared| run_prepared(prepared, events, run)),
    )
    .await
}

async fn run_prepared(
    prepared: Prepared<'_>,
    events: &UnboundedSender<Event>,
    run: &RunHandle,
) -> Message {
    let (call, result, display) = match prepared {
        Prepared::Ready(call, tool) => {
            let result = call_tool(tool, &call, events, run).await;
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

/// Runs one call. An abort cancels it, and it gets a moment to return before it is given up on.
async fn call_tool(
    tool: &RegisteredTool,
    call: &ToolCall,
    events: &UnboundedSender<Event>,
    run: &RunHandle,
) -> ToolResult {
    let (latest, progress) = watch::channel(None);
    let cx = ToolCx::new(run.cancel().clone(), move |output| {
        latest.send_replace(Some(output));
    });
    let running = within_grace(
        run.cancel(),
        tool.plugin.call_tool(&call.name, call.args.clone(), &cx),
    );
    tokio::select! {
        biased;
        result = running => result.unwrap_or_else(|| ToolResult::error(DID_NOT_STOP)),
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
