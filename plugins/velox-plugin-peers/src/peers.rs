//! Blocking checks put a notice in the queue before the boundary that will take it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use velox_sdk::{
    CoreHandle, HookCx, Input, InputAction, InputHook, NotifyLevel, PluginError, PromptSection,
    SystemPrompt, ToolCall, ToolResult, ToolResultHook,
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
    handle: Option<String>,
    warned_missing: bool,
    pending: Pending,
    notified: BTreeMap<PathBuf, Baseline>,
    checked: BTreeMap<PathBuf, (Baseline, Stamp)>,
}

#[derive(PartialEq, Eq, Clone, Deserialize, Serialize)]
struct Baseline {
    call_id: String,
    turn: usize,
    hash: String,
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    path: PathBuf,
    baseline: Baseline,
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

impl Peers {
    async fn check(
        &self,
        core: &CoreHandle,
        input: Option<&str>,
        completed: Option<(ToolCall, ToolResult)>,
    ) -> Result<(), PluginError> {
        // Tool-result hooks for parallel calls can arrive together; only one check may decide
        // which files have just been announced or initialize a session's handle.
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
        let handle = if let Some(handle) = entries
            .iter()
            .find(|entry| entry.kind == HANDLE_ENTRY)
            .and_then(|entry| entry.data.as_str())
        {
            handle.to_owned()
        } else {
            let handle = journal.new_handle().await?;
            core.append_entry(HANDLE_ENTRY, serde_json::json!(handle))
                .await?;
            handle
        };
        if state.handle.as_ref() != Some(&handle) {
            state.pending = Pending::default();
            state.notified.clear();
            state.checked.clear();
            core.set_status("handle", Some(handle.clone())).await?;
            state.handle = Some(handle.clone());
        }
        // Receipts remember delivery, not the tracked set. Like the handle, they survive
        // resume/reload and are cut with the turn, including own-bash suppressions.
        state.notified = entries
            .iter()
            .filter(|entry| entry.kind == NOTICED_ENTRY)
            .filter_map(|entry| serde_json::from_value::<Vec<Receipt>>(entry.data.clone()).ok())
            .flatten()
            .map(|receipt| (receipt.path, receipt.baseline))
            .collect();
        let messages = core.messages().await?;
        let topic = history::topic(&messages, input);
        let own_bash = completed
            .as_ref()
            .is_some_and(|(call, _)| call.name == "bash");
        if let Some((call, result)) = completed {
            if matches!(call.name.as_str(), "write" | "edit")
                && let Some(file) = history::file_result(&call.name, &result)
            {
                journal.append(&handle, &topic, &file).await?;
            }
            state.pending.push(call, &result, &messages);
        }
        state
            .detect(core, &journal, &handle, &messages, own_bash)
            .await
    }
}

impl State {
    async fn detect(
        &mut self,
        core: &CoreHandle,
        journal: &Journal,
        handle: &str,
        messages: &[velox_sdk::Message],
        own_bash: bool,
    ) -> Result<(), PluginError> {
        let tracked = self.pending.tracked(messages);
        self.notified.retain(|path, baseline| {
            tracked
                .get(path)
                .is_some_and(|seen| Baseline::from(seen) == *baseline)
        });
        self.checked.retain(|path, (baseline, _)| {
            tracked
                .get(path)
                .is_some_and(|seen| Baseline::from(seen) == *baseline)
        });
        let mut writers = None;
        let mut changes = Vec::new();
        let mut announced = Vec::new();
        for (path, seen) in tracked {
            let baseline = Baseline::from(&seen);
            if self.notified.get(&path) == Some(&baseline) {
                continue;
            }
            let stamp = Stamp::of(&path).await?;
            if let Some(stamp) = &stamp
                && self
                    .checked
                    .get(&path)
                    .is_some_and(|(checked, old)| checked == &baseline && old == stamp)
            {
                continue;
            }
            // The published fingerprint has no inode. Hash the first observation of a new
            // baseline too, rather than trusting a rename that preserved size and mtime.
            let hash = files::hash(&path).await?;
            if hash.as_deref() == Some(&seen.file.fingerprint.sha256) {
                if let Some(stamp) = stamp {
                    self.checked.insert(path, (baseline, stamp));
                }
                continue;
            }
            let writers = match &writers {
                Some(writers) => writers,
                None => writers.insert(journal.writers().await?),
            };
            let writer = hash.as_deref().and_then(|hash| {
                writers
                    .iter()
                    .rev()
                    .find(|writer| writer.claims(&path, hash, handle))
            });
            if !own_bash || writer.is_some() {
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
            }
            announced.push(Receipt { path, baseline });
        }
        if !changes.is_empty() {
            core.notify_agent(changes.join("\n")).await?;
        }
        if !announced.is_empty() {
            let data = serde_json::to_value(&announced)
                .map_err(|error| PluginError::new(error.to_string()))?;
            core.append_entry(NOTICED_ENTRY, data).await?;
        }
        Ok(())
    }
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
