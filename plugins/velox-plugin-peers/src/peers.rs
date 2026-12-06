//! Blocking checks put a notice in the queue before the boundary that will take it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use velox_sdk::{
    CoreHandle, HookCx, HostInfo, Input, InputAction, InputHook, Message, NotifyLevel, PluginEntry,
    PluginError, PromptSection, SystemPrompt, ToolCall, ToolResult, ToolResultHook,
};

use crate::files::{self, Stamp};
use crate::history::{self, Files, Seen};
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
    warned_missing: bool,
    /// The session generation being followed; `None` until the first check.
    session: Option<Followed>,
}

/// One session generation, followed from its history: rebuilt from the start when the generation
/// changes (new, resume, amend, reload), and otherwise kept up to date from the messages added
/// since the last check.
struct Followed {
    generation: u64,
    handle: String,
    journal: Journal,
    /// How many of the session's messages have been taken in.
    read: usize,
    files: Files,
    receipts: Receipts,
    queued: BTreeMap<PathBuf, Baseline>,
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

/// What the receipts say has been told, or suppressed, about which files.
#[derive(Default)]
struct Receipts {
    /// How many receipts there have been: the order they were written in.
    written: usize,
    /// Notices not yet seen delivered.
    awaiting: Vec<Awaiting>,
    /// The baseline each file was last told or suppressed at, by the latest receipt that
    /// applies, with that receipt's place.
    notified: BTreeMap<PathBuf, (usize, Baseline)>,
}

/// A notice that was queued and is not yet seen delivered.
struct Awaiting {
    /// Where its receipt is in the order receipts were written in.
    place: usize,
    text: String,
    /// How many messages the session had when it was queued: it is delivered after them.
    after: usize,
    files: BTreeMap<PathBuf, Baseline>,
}

impl Receipts {
    fn of(entries: &[PluginEntry]) -> Self {
        let mut receipts = Self::default();
        entries
            .iter()
            .filter(|entry| entry.kind == NOTICED_ENTRY)
            .filter_map(|entry| serde_json::from_value::<Receipt>(entry.data.clone()).ok())
            .for_each(|receipt| receipts.add(receipt));
        receipts
    }

    /// Takes in a receipt written after the others. A suppression applies at once; a notice only
    /// once the history shows it was delivered, since queueing is not delivery.
    fn add(&mut self, receipt: Receipt) {
        let place = self.written;
        self.written += 1;
        match receipt {
            Receipt::Notice { text, after, files } => self.awaiting.push(Awaiting {
                place,
                text,
                after,
                files,
            }),
            Receipt::Suppressed { files } => self.apply(place, files),
        }
    }

    /// Takes in `message`, the one at `index` in the history. A notice of this plugin's there
    /// proves delivered every awaiting notice with its text that was queued before it.
    fn observe(&mut self, index: usize, message: &Message) {
        let Message::AgentNotice { plugin, text } = message else {
            return;
        };
        if plugin != crate::ID {
            return;
        }
        let (delivered, awaiting) = std::mem::take(&mut self.awaiting)
            .into_iter()
            .partition(|awaiting: &Awaiting| awaiting.text == *text && awaiting.after <= index);
        self.awaiting = awaiting;
        for notice in delivered {
            self.apply(notice.place, notice.files);
        }
    }

    /// Takes `files` as told or suppressed by the receipt at `place`, except a file a later
    /// receipt already speaks for.
    fn apply(&mut self, place: usize, files: BTreeMap<PathBuf, Baseline>) {
        for (path, baseline) in files {
            let applied = self.notified.get(&path).map(|(applied, _)| *applied);
            if applied.is_none_or(|applied| applied < place) {
                self.notified.insert(path, (place, baseline));
            }
        }
    }

    /// Whether the file at `path` was told or suppressed at `baseline`.
    fn covers(&self, path: &Path, baseline: &Baseline) -> bool {
        self.notified
            .get(path)
            .is_some_and(|(_, notified)| notified == baseline)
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
        let followed = match &mut state.session {
            Some(followed) if followed.generation == info.session_generation => followed,
            session => session.insert(Followed::start(core, &info).await?),
        };
        followed.catch_up(core).await?;
        let own_bash = completed
            .as_ref()
            .is_some_and(|(call, _)| call.name == "bash");
        if let Some((call, result)) = completed {
            if let Some(file) = history::write_result(&call.name, &result) {
                let topic = followed.files.topic(input);
                followed
                    .journal
                    .append(&followed.handle, &topic, &file)
                    .await?;
            }
            followed.files.push(call, &result);
        }
        followed.detect(core, own_bash).await
    }
}

impl Followed {
    /// Starts following the session `info` describes, from the start of its history.
    async fn start(core: &CoreHandle, info: &HostInfo) -> Result<Self, PluginError> {
        let mut journal = Journal::open(&info.cwd, info.data_dir.as_deref()).await?;
        let entries = core.entries().await?;
        let handle = session_handle(core, &journal, &entries).await?;
        journal.hold(&handle)?;
        core.set_status("handle", Some(handle.clone())).await?;
        Ok(Self {
            generation: info.session_generation,
            handle,
            journal,
            read: 0,
            files: Files::default(),
            receipts: Receipts::of(&entries),
            queued: BTreeMap::new(),
            stat_verified: BTreeMap::new(),
        })
    }

    /// Takes in the messages added to the history since the last check.
    async fn catch_up(&mut self, core: &CoreHandle) -> Result<(), PluginError> {
        let added = core.messages_since(self.read).await?;
        for (index, message) in (self.read..).zip(&added) {
            self.files.observe(index, message);
            self.receipts.observe(index, message);
        }
        self.read += added.len();
        Ok(())
    }

    async fn append_receipt(
        &mut self,
        core: &CoreHandle,
        receipt: Receipt,
    ) -> Result<(), PluginError> {
        let data =
            serde_json::to_value(&receipt).map_err(|error| PluginError::new(error.to_string()))?;
        core.append_entry(NOTICED_ENTRY, data).await?;
        self.receipts.add(receipt);
        Ok(())
    }

    async fn detect(&mut self, core: &CoreHandle, own_bash: bool) -> Result<(), PluginError> {
        let tracked = self.files.tracked();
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
            if self.receipts.covers(&path, &baseline) || self.queued.get(&path) == Some(&baseline) {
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
                None => writers.insert(self.journal.writers().await),
            };
            let writer = hash.as_deref().and_then(|hash| {
                writers
                    .iter()
                    .rev()
                    .find(|writer| writer.claims(&path, hash, &self.handle))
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
            let notice = Receipt::Notice {
                text,
                after: self.read,
                files: announced,
            };
            self.append_receipt(core, notice).await?;
        }
        if !suppressed.is_empty() {
            let suppression = Receipt::Suppressed { files: suppressed };
            self.append_receipt(core, suppression).await?;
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

fn still_tracked(tracked: &BTreeMap<PathBuf, Seen>, path: &Path, baseline: &Baseline) -> bool {
    tracked
        .get(path)
        .is_some_and(|seen| Baseline::from(seen) == *baseline)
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
