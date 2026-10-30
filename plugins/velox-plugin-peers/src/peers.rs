//! Blocking checks put a notice in the queue before the boundary that will take it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use velox_sdk::{
    CoreHandle, HookCx, Input, InputAction, InputHook, Message, NotifyLevel, PluginEntry,
    PluginError, PromptSection, SystemPrompt, ToolCall, ToolResult, ToolResultHook,
};

use crate::files::{self, Stamp};
use crate::history::{self, Pending, Seen};
use crate::journal::Journal;

const PROMPT: &str = "Other velox sessions may be working in this repository at the same time. If a file you read changes, you will be told; read it again before relying on it.";
const HANDLE_ENTRY: &str = "handle";
const NOTICED_ENTRY: &str = "noticed";

#[derive(Clone)]
pub(crate) struct Peers {
    state: Arc<Mutex<State>>,
    enabled: Arc<AtomicBool>,
}

impl Default for Peers {
    fn default() -> Self {
        Self {
            state: Arc::default(),
            enabled: Arc::new(AtomicBool::new(true)),
        }
    }
}

#[derive(Default)]
struct State {
    session: Option<(String, u64)>,
    warned_missing: bool,
    pending: Pending,
    queued: BTreeMap<PathBuf, Baseline>,
    notified: BTreeMap<PathBuf, Baseline>,
    stat_verified: BTreeMap<PathBuf, (Baseline, Stamp)>,
}

#[derive(PartialEq, Eq, Clone, Deserialize, Serialize)]
struct Baseline {
    call_id: String,
    turn: usize,
    hash: String,
}

impl From<&Seen> for Baseline {
    fn from(seen: &Seen) -> Self {
        Self {
            call_id: seen.call_id.clone(),
            turn: seen.turn,
            hash: seen.file.fingerprint.sha256.clone(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "delivery", rename_all = "snake_case")]
enum Receipt {
    Notice {
        text: String,
        after: usize,
        files: BTreeMap<PathBuf, Baseline>,
    },
    Suppressed {
        files: BTreeMap<PathBuf, Baseline>,
    },
}

impl Receipt {
    fn delivered(self, messages: &[Message]) -> Option<BTreeMap<PathBuf, Baseline>> {
        match self {
            Self::Notice { text, after, files } => messages
                .iter()
                .skip(after)
                .any(|message| match message {
                    Message::AgentNotice {
                        plugin,
                        text: delivered,
                    } => plugin == crate::ID && delivered == &text,
                    Message::Assistant(_) | Message::User { .. } | Message::ToolResult { .. } => {
                        false
                    }
                })
                .then_some(files),
            Self::Suppressed { files } => Some(files),
        }
    }
}

enum Observation {
    Unchanged,
    Changed(Option<String>),
}

impl Peers {
    async fn check(
        &self,
        core: &CoreHandle,
        input: Option<&str>,
        completed: Option<(ToolCall, ToolResult)>,
    ) -> Result<(), PluginError> {
        // Parallel tool-result hooks must not race delivery or handle initialization.
        let mut state = self.state.lock().await;
        let info = core.info().await?;
        let enabled = info.plugins.iter().any(|id| id == "files");
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            if !state.warned_missing {
                core.notify_user(
                    NotifyLevel::Warning,
                    "Peer notices need the files plugin; peers is inactive.",
                )
                .await?;
                state.warned_missing = true;
            }
            return Ok(());
        }
        let journal = Journal::open(&info.cwd, info.data_dir.as_deref()).await?;
        let entries = core.entries().await?;
        let handle = session_handle(core, &journal, &entries).await?;
        let session = (handle.clone(), info.session_generation);
        if state.session.as_ref() != Some(&session) {
            state.pending = Pending::default();
            state.queued.clear();
            state.stat_verified.clear();
            core.set_status("handle", Some(handle.clone())).await?;
            state.session = Some(session);
        }
        let messages = core.messages().await?;
        // Queueing is not delivery. An input's receipt precedes its user message, so amend can
        // keep that receipt while cutting the notice. Only surviving messages prove delivery.
        state.notified = entries
            .iter()
            .filter(|entry| entry.kind == NOTICED_ENTRY)
            .filter_map(|entry| serde_json::from_value::<Receipt>(entry.data.clone()).ok())
            .filter_map(|receipt| receipt.delivered(&messages))
            .flatten()
            .collect();
        let own_bash = completed
            .as_ref()
            .is_some_and(|(call, _)| call.name == "bash");
        if let Some((call, result)) = completed {
            if let Some(file) = history::write_result(&call.name, &result) {
                journal
                    .append(&handle, &history::topic(&messages, input), &file)
                    .await?;
            }
            state.pending.push(call, &result, &messages);
        }
        state
            .detect(core, &journal, &handle, &messages, own_bash)
            .await
    }
}

async fn session_handle(
    core: &CoreHandle,
    journal: &Journal,
    entries: &[PluginEntry],
) -> Result<String, PluginError> {
    if let Some(handle) = entries
        .iter()
        .find(|entry| entry.kind == HANDLE_ENTRY)
        .and_then(|entry| entry.data.as_str())
    {
        return Ok(handle.to_owned());
    }
    let handle = journal.new_handle().await?;
    core.append_entry(HANDLE_ENTRY, serde_json::json!(handle))
        .await?;
    Ok(handle)
}

impl State {
    async fn detect(
        &mut self,
        core: &CoreHandle,
        journal: &Journal,
        handle: &str,
        messages: &[Message],
        own_bash: bool,
    ) -> Result<(), PluginError> {
        let tracked = self.pending.tracked(messages);
        self.queued
            .retain(|path, baseline| still_tracked(&tracked, path, baseline));
        self.stat_verified
            .retain(|path, (baseline, _)| still_tracked(&tracked, path, baseline));
        let mut writers = None;
        let mut changes = Vec::new();
        let mut announced = BTreeMap::new();
        let mut suppressed = BTreeMap::new();
        for (path, seen) in tracked {
            let baseline = Baseline::from(&seen);
            if self.notified.get(&path) == Some(&baseline)
                || self.queued.get(&path) == Some(&baseline)
            {
                continue;
            }
            let hash = match self.inspect(&seen).await {
                Ok(Observation::Unchanged) => continue,
                Ok(Observation::Changed(hash)) => hash,
                Err(error) => {
                    if own_bash {
                        suppressed.insert(path, baseline);
                    } else {
                        changes.push(format!(
                            "Could not inspect {} since you read it — {error}",
                            path.display()
                        ));
                        announced.insert(path, baseline);
                    }
                    continue;
                }
            };
            let writers = match &writers {
                Some(writers) => writers,
                None => writers.insert(journal.writers().await),
            };
            let writer = hash.as_deref().and_then(|hash| {
                writers
                    .iter()
                    .rev()
                    .find(|writer| writer.claims(&path, hash, handle))
            });
            if own_bash && writer.is_none() {
                suppressed.insert(path, baseline);
                continue;
            }
            let attribution = writer.map_or_else(
                || "not from a Peer's edit or write".to_owned(),
                |writer| format!("by Peer {} ({:?})", writer.handle, writer.topic),
            );
            let change = if hash.is_none() {
                "was deleted"
            } else {
                "changed"
            };
            changes.push(format!(
                "{} {change} since you read it — {attribution}",
                path.display()
            ));
            announced.insert(path, baseline);
        }
        if !changes.is_empty() {
            let text = changes.join("\n");
            core.notify_agent(text.clone()).await?;
            self.queued.extend(announced.clone());
            append_receipt(
                core,
                Receipt::Notice {
                    text,
                    after: messages.len(),
                    files: announced,
                },
            )
            .await?;
        }
        if !suppressed.is_empty() {
            append_receipt(core, Receipt::Suppressed { files: suppressed }).await?;
        }
        Ok(())
    }

    async fn inspect(&mut self, seen: &Seen) -> Result<Observation, PluginError> {
        let path = &seen.file.path;
        let baseline = Baseline::from(seen);
        let stamp = Stamp::of(path).await?;
        if let Some(stamp) = &stamp
            && self
                .stat_verified
                .get(path)
                .is_some_and(|(checked, old)| checked == &baseline && old == stamp)
        {
            return Ok(Observation::Unchanged);
        }
        // Published fingerprints have no inode, so the first observation must be hashed too.
        let hash = files::hash(path).await?;
        if hash.as_deref() != Some(&seen.file.fingerprint.sha256) {
            return Ok(Observation::Changed(hash));
        }
        if let Some(stamp) = stamp {
            self.stat_verified.insert(path.clone(), (baseline, stamp));
        }
        Ok(Observation::Unchanged)
    }
}

fn still_tracked(tracked: &BTreeMap<PathBuf, Seen>, path: &Path, baseline: &Baseline) -> bool {
    tracked
        .get(path)
        .is_some_and(|seen| Baseline::from(seen) == *baseline)
}

async fn append_receipt(core: &CoreHandle, receipt: Receipt) -> Result<(), PluginError> {
    let data =
        serde_json::to_value(receipt).map_err(|error| PluginError::new(error.to_string()))?;
    core.append_entry(NOTICED_ENTRY, data).await
}

impl InputHook for Peers {
    async fn input(&self, input: Input, cx: &HookCx) -> Result<InputAction, PluginError> {
        self.check(cx.core(), Some(&input.text), None).await?;
        Ok(InputAction::Continue { text: input.text })
    }
}

impl ToolResultHook for Peers {
    async fn tool_result(
        &self,
        call: ToolCall,
        result: ToolResult,
        cx: &HookCx,
    ) -> Result<ToolResult, PluginError> {
        self.check(cx.core(), None, Some((call, result.clone())))
            .await?;
        Ok(result)
    }
}

impl SystemPrompt for Peers {
    fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send {
        std::future::ready(Ok(if self.enabled.load(Ordering::Relaxed) {
            vec![PromptSection::new(crate::ID, PROMPT)]
        } else {
            Vec::new()
        }))
    }
}
