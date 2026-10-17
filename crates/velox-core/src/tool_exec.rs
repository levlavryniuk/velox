//! Running the tool calls of one assistant message.
//!
//! Consecutive `Parallel` calls form a group that runs concurrently; a `Sequential` call is a
//! barrier that runs alone. A call is prepared (looked up and validated) right before its group
//! starts, and results come back in call order whatever order the calls finish in.

use futures_util::future::join_all;
use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::{Cancel, ToolCx};
use velox_protocol::{ExecutionMode, Message, ToolCall, ToolResult};

use crate::event::{Event, send};
use crate::tools::{RegisteredTool, ToolRegistry};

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
    for call in &prepared {
        let (Prepared::Ready(call, _) | Prepared::Rejected(call, _)) = call;
        send(events, Event::ToolStart(call.clone()));
    }
    join_all(
        prepared
            .into_iter()
            .map(|prepared| run_prepared(prepared, events)),
    )
    .await
}

async fn run_prepared(prepared: Prepared<'_>, events: &UnboundedSender<Event>) -> Message {
    let (call, result) = match prepared {
        Prepared::Ready(call, tool) => {
            let result = call_tool(tool, &call, events).await;
            (call, result)
        }
        Prepared::Rejected(call, reason) => (call, ToolResult::error(reason)),
    };
    send(
        events,
        Event::ToolEnd {
            id: call.id.clone(),
            result: result.clone(),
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
    let progress_events = events.clone();
    let id = call.id.clone();
    let cx = ToolCx::new(Cancel::new(), move |output| {
        send(
            &progress_events,
            Event::ToolProgress {
                id: id.clone(),
                output,
            },
        );
    });
    tool.plugin
        .call_tool(&call.name, call.args.clone(), &cx)
        .await
}
