//! History is authoritative; pending results bridge the gap before the Core saves a turn.
//!
//! The history is followed message by message: within one session generation it only grows, so
//! each message is looked at once.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use velox_sdk::{Message, TextWithImages, ToolCall, ToolResult};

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

/// The files the session has read or written, as its history and its pending results show them.
#[derive(Default)]
pub(crate) struct Files {
    /// The text of the first user message, once the history has one.
    first_input: Option<String>,
    /// The turn of the latest assistant message to make each call, and the tool it calls.
    calls: HashMap<String, (usize, String)>,
    /// The latest file result of each path in the history.
    persisted: BTreeMap<PathBuf, Seen>,
    /// File results the hook has seen and the history does not have yet: the turn of their call,
    /// the call and the file.
    pending: Vec<(usize, ToolCall, FileState)>,
}

impl Files {
    /// Takes in `message`, the one at `index` in the history.
    pub(crate) fn observe(&mut self, index: usize, message: &Message) {
        match message {
            Message::Assistant(answer) => {
                for call in answer.tool_calls() {
                    self.calls
                        .insert(call.id.clone(), (index, call.name.clone()));
                }
            }
            Message::ToolResult { call_id, result } => {
                let Some((turn, name)) = self.calls.get(call_id) else {
                    return;
                };
                let turn = *turn;
                self.pending
                    .retain(|(pending_turn, call, _)| (*pending_turn, &call.id) != (turn, call_id));
                if let Some(file) = file_result(name, result) {
                    let seen = Seen {
                        call_id: call_id.clone(),
                        turn,
                        file,
                    };
                    self.persisted.insert(seen.file.path.clone(), seen);
                }
            }
            Message::User { content } => {
                self.first_input
                    .get_or_insert_with(|| TextWithImages::from_blocks(content).text);
            }
            Message::AgentNotice { .. } => {}
        }
    }

    /// Keeps the file `result` of `call` until the history has it. The call must be in the
    /// history already, as it is once the model has made it.
    pub(crate) fn push(&mut self, call: ToolCall, result: &ToolResult) {
        if let Some(file) = file_result(&call.name, result)
            && let Some(&(turn, _)) = self.calls.get(&call.id)
        {
            self.pending.push((turn, call, file));
        }
    }

    /// The latest result of each file, a pending one over one in the history.
    pub(crate) fn tracked(&self) -> BTreeMap<PathBuf, Seen> {
        let mut tracked = self.persisted.clone();
        for (turn, call, file) in &self.pending {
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

    /// What the session is about, for Peers: the first line of its first user message, or of
    /// `input` while it has none.
    pub(crate) fn topic(&self, input: Option<&str>) -> String {
        self.first_input
            .as_deref()
            .or(input)
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(60)
            .collect()
    }
}
