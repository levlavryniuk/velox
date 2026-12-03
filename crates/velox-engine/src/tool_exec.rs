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
//! A call is guarded before it runs and its result is rewritten after: the `tool_call` hook
//! chain sees a call that passed validation and may rewrite its arguments (validated again) or
//! block it, and the `tool_result` chain sees what a call that ran returned.
//!
//! Each event carries the lines the tool's plugin renders for it. A tool that reports progress
//! faster than [`PROGRESS_INTERVAL`] is reported at that pace, latest output first, so a chatty
//! tool costs the Front-end and the plugin's renderer a bounded amount.

use std::convert::Infallible;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::watch;
use velox_plugin::ToolCx;
use velox_protocol::{ExecutionMode, Message, ToolCall, ToolOutput, ToolResult};

use crate::control::{RunHandle, Skip, within_grace};
use crate::event::{Emitter, Event};
use crate::load::Loaded;
use crate::tools::{RegisteredTool, ToolRegistry};

/// The shortest time between two progress events of one call.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// The result of a call that did not stop when the run was aborted.
const DID_NOT_STOP: &str = "aborted: the tool did not stop when asked";

/// Runs `calls` and returns one tool-result message per call, in call order.
pub(crate) async fn execute(
    loaded: &Loaded,
    calls: Vec<ToolCall>,
    events: &Emitter,
    run: &RunHandle,
) -> Vec<Message> {
    let mut results = Vec::with_capacity(calls.len());
    let mut skip = None;
    for (index, group) in groups(&loaded.tools, calls).into_iter().enumerate() {
        // A steer is taken after a group, so one that came while the message streamed does not
        // skip the first.
        let pending = if index == 0 {
            run.is_aborted().then_some(Skip::Aborted)
        } else {
            run.skip_reason()
        };
        skip = pending.or(skip);
        // Prepared one after the other, so a guard sees what the calls before it decided.
        let mut prepared = Vec::with_capacity(group.len());
        for call in group {
            prepared.push(match skip {
                Some(why) => Prepared::Rejected(call, why.result().to_owned()),
                None => prepare(loaded, call, events).await,
            });
        }
        results.extend(run_group(loaded, prepared, events, run).await);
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

/// Looks `call` up, validates it, and asks the `tool_call` hooks. What they rewrite is
/// validated again, so a hook cannot hand a tool arguments it did not declare.
async fn prepare<'a>(loaded: &'a Loaded, call: ToolCall, events: &Emitter) -> Prepared<'a> {
    let Some(tool) = loaded.tools.get(&call.name) else {
        let reason = format!("unknown tool `{}`", call.name);
        return Prepared::Rejected(call, reason);
    };
    if let Err(reason) = tool.validate(&call.args) {
        return Prepared::Rejected(call, reason);
    }
    let guarded = match loaded.hooks.tool_call(call.clone(), events).await {
        Ok(guarded) => guarded,
        Err(reason) => return Prepared::Rejected(call, reason),
    };
    if guarded.args != call.args
        && let Err(reason) = tool.validate(&guarded.args)
    {
        return Prepared::Rejected(guarded, reason);
    }
    Prepared::Ready(guarded, tool)
}

async fn run_group(
    loaded: &Loaded,
    prepared: Vec<Prepared<'_>>,
    events: &Emitter,
    run: &RunHandle,
) -> Vec<Message> {
    let headers = join_all(prepared.iter().map(|prepared| async move {
        match prepared {
            Prepared::Ready(call, tool) => tool.display_call(call, events).await,
            Prepared::Rejected(..) => None,
        }
    }))
    .await;
    for (prepared, display) in prepared.iter().zip(headers) {
        let (Prepared::Ready(call, _) | Prepared::Rejected(call, _)) = prepared;
        let call = call.clone();
        events.send(Event::ToolStart { call, display });
    }
    join_all(
        prepared
            .into_iter()
            .map(|prepared| run_prepared(loaded, prepared, events, run)),
    )
    .await
}

async fn run_prepared(
    loaded: &Loaded,
    prepared: Prepared<'_>,
    events: &Emitter,
    run: &RunHandle,
) -> Message {
    let (call, result, display) = match prepared {
        Prepared::Ready(call, tool) => {
            let returned = call_tool(tool, &call, events, run).await;
            let result = loaded.hooks.tool_result(&call, returned, events).await;
            let display = tool.display_result(&call, &result, false, events).await;
            (call, result, display)
        }
        Prepared::Rejected(call, reason) => (call, ToolResult::error(reason), None),
    };
    events.send(Event::ToolEnd {
        id: call.id.clone(),
        result: result.clone(),
        display,
    });
    Message::ToolResult {
        call_id: call.id,
        result,
    }
}

/// Runs one call. An abort cancels it, and it gets a moment to return before it is given up on.
async fn call_tool(
    tool: &RegisteredTool,
    call: &ToolCall,
    events: &Emitter,
    run: &RunHandle,
) -> ToolResult {
    let (latest, progress) = watch::channel(None);
    let cx = ToolCx::new(run.cancel().clone(), move |output| {
        latest.send_replace(Some(output));
    })
    .with_call_id(call.id.clone());
    let running = within_grace(
        run.cancel(),
        tool.owner
            .plugin
            .call_tool(&call.name, call.args.clone(), &cx),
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
    events: &Emitter,
) -> Infallible {
    while progress.changed().await.is_ok() {
        let Some(output) = progress.borrow_and_update().clone() else {
            continue;
        };
        let display = tool
            .display_result(call, &ToolResult::success(output.clone()), true, events)
            .await;
        events.send(Event::ToolProgress {
            id: call.id.clone(),
            output,
            display,
        });
        tokio::time::sleep(PROGRESS_INTERVAL).await;
    }
    // The sender lives in the call's context, so the call must have ended.
    std::future::pending().await
}
