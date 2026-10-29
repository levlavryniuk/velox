//! History is authoritative; pending results bridge the gap before the Core saves a turn.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use velox_sdk::{Message, ToolCall, ToolResult};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Fingerprint {
    pub(crate) size: u64,
    pub(crate) modified_ns: Option<u64>,
    pub(crate) sha256: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct FileState {
    pub(crate) path: PathBuf,
    pub(crate) fingerprint: Fingerprint,
}

#[derive(Clone)]
pub(crate) struct Seen {
    pub(crate) call_id: String,
    pub(crate) turn: usize,
    pub(crate) file: FileState,
}

pub(crate) fn file_result(name: &str, result: &ToolResult) -> Option<FileState> {
    if result.is_error || !matches!(name, "read" | "write" | "edit") {
        return None;
    }
    serde_json::from_value(result.details.clone()).ok()
}

pub(crate) fn write_result(name: &str, result: &ToolResult) -> Option<FileState> {
    matches!(name, "write" | "edit")
        .then(|| file_result(name, result))
        .flatten()
}

#[derive(Default)]
pub(crate) struct Pending(Vec<(usize, ToolCall, FileState)>);

impl Pending {
    pub(crate) fn push(&mut self, call: ToolCall, result: &ToolResult, messages: &[Message]) {
        if let Some(file) = file_result(&call.name, result)
            && let Some(turn) = messages
                .iter()
                .rposition(|message| contains_call(message, &call))
        {
            self.0.push((turn, call, file));
        }
    }

    pub(crate) fn tracked(&mut self, messages: &[Message]) -> BTreeMap<PathBuf, Seen> {
        let mut calls = HashMap::new();
        let mut finished = HashSet::new();
        let mut tracked = BTreeMap::new();
        for (turn, message) in messages.iter().enumerate() {
            match message {
                Message::Assistant(answer) => {
                    for call in answer.tool_calls() {
                        calls.insert(call.id.as_str(), (turn, call.name.as_str()));
                    }
                }
                Message::ToolResult { call_id, result } => {
                    if let Some(&(turn, name)) = calls.get(call_id.as_str()) {
                        finished.insert((turn, call_id.as_str()));
                        if let Some(file) = file_result(name, result) {
                            tracked.insert(
                                file.path.clone(),
                                Seen {
                                    call_id: call_id.clone(),
                                    turn,
                                    file,
                                },
                            );
                        }
                    }
                }
                Message::User { .. } | Message::AgentNotice { .. } => {}
            }
        }
        // A cut can remove an unpersisted result's call, so it must not resurrect discarded work.
        self.0.retain(|(turn, call, _)| {
            messages
                .get(*turn)
                .is_some_and(|message| contains_call(message, call))
                && !finished.contains(&(*turn, call.id.as_str()))
        });
        for (turn, call, file) in &self.0 {
            tracked.insert(
                file.path.clone(),
                Seen {
                    call_id: call.id.clone(),
                    turn: *turn,
                    file: file.clone(),
                },
            );
        }
        tracked
    }
}

fn contains_call(message: &Message, call: &ToolCall) -> bool {
    matches!(message, Message::Assistant(answer) if answer.tool_calls().any(|candidate| candidate.id == call.id))
}

pub(crate) fn topic(messages: &[Message], input: Option<&str>) -> String {
    messages
        .iter()
        .find_map(|message| match message {
            Message::User { text } => Some(text.as_str()),
            Message::Assistant(_) | Message::AgentNotice { .. } | Message::ToolResult { .. } => {
                None
            }
        })
        .or(input)
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect()
}
