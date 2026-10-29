//! How tool calls look, as the plugins that own the tools render them.
//!
//! A live run attaches the lines to its events as it goes ([`crate::tool_exec`]). A Front-end
//! that shows a stored session asks for the whole history at once instead, so a subprocess
//! plugin is asked once per session, not once per call.

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::future::join_all;
use tokio::sync::mpsc::UnboundedSender;
use velox_protocol::{DisplayLines, DisplayRequest, Message, NotifyLevel, ToolCall};

use crate::tools::{ToolOwner, ToolRegistry};
use crate::ui::UiEvent;

/// How the plugin that owns a tool rendered one of its calls and the result that call got.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolDisplay {
    /// The header, or `None` for the Front-end's default.
    pub call: DisplayLines,
    /// The body of the final result, or `None` for the Front-end's default.
    pub result: DisplayLines,
}

/// The requests for one plugin, and which call each answer belongs to.
struct Batch {
    owner: Arc<ToolOwner>,
    requests: Vec<DisplayRequest>,
    answers: Vec<(String, Part)>,
}

#[derive(Clone, Copy)]
enum Part {
    Call,
    Result,
}

/// The display of every tool call in `history`, by call id. A call whose tool is not loaded has
/// no entry. A plugin that does not answer in time is reported to `notices`.
pub(crate) async fn tool_displays(
    tools: &ToolRegistry,
    history: &[Message],
    notices: &UnboundedSender<UiEvent>,
) -> HashMap<String, ToolDisplay> {
    let mut batches: Vec<Batch> = Vec::new();
    let mut calls: HashMap<&str, &ToolCall> = HashMap::new();
    for message in history {
        match message {
            Message::Assistant(answer) => {
                for call in answer.tool_calls() {
                    calls.insert(&call.id, call);
                    let request = DisplayRequest::Call {
                        tool: call.name.clone(),
                        args: call.args.clone(),
                    };
                    enqueue(&mut batches, tools, call, request, Part::Call);
                }
            }
            Message::ToolResult { call_id, result } => {
                let Some(call) = calls.get(call_id.as_str()) else {
                    continue;
                };
                let request = DisplayRequest::Result {
                    tool: call.name.clone(),
                    args: call.args.clone(),
                    result: result.clone(),
                    partial: false,
                };
                enqueue(&mut batches, tools, call, request, Part::Result);
            }
            Message::User { .. } | Message::AgentNotice { .. } => {}
        }
    }

    let answered = join_all(batches.into_iter().map(|batch| async move {
        let rendered = batch.owner.display(batch.requests).await;
        if let Some(text) = rendered.warning {
            // The Front-end may be gone, and then there is no one to tell.
            let notice = UiEvent::Notify {
                plugin: "velox".to_owned(),
                level: NotifyLevel::Warning,
                text,
            };
            notices.send(notice).ok();
        }
        batch.answers.into_iter().zip(rendered.lines)
    }))
    .await;
    let mut displays: HashMap<String, ToolDisplay> = HashMap::new();
    for ((id, part), lines) in answered.into_iter().flatten() {
        let display = displays.entry(id).or_default();
        match part {
            Part::Call => display.call = lines,
            Part::Result => display.result = lines,
        }
    }
    displays
}

/// Adds `request`, about `call`, to the batch of the plugin that owns the call's tool.
fn enqueue(
    batches: &mut Vec<Batch>,
    tools: &ToolRegistry,
    call: &ToolCall,
    request: DisplayRequest,
    part: Part,
) {
    let Some(tool) = tools.get(&call.name) else {
        return;
    };
    let index = batches
        .iter()
        .position(|batch| Arc::ptr_eq(&batch.owner, &tool.owner))
        .unwrap_or_else(|| {
            batches.push(Batch {
                owner: Arc::clone(&tool.owner),
                requests: Vec::new(),
                answers: Vec::new(),
            });
            batches.len() - 1
        });
    if let Some(batch) = batches.get_mut(index) {
        batch.requests.push(request);
        batch.answers.push((call.id.clone(), part));
    }
}
