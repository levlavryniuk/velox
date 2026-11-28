//! The `amend` hook: puts back what `edit` and `write` changed in the turns an amend discarded.
//!
//! Per file, the first discarded change says what the file held before the turns, and the last
//! says what the session left in it. The file is put back only if it still holds that: anything
//! else was changed by someone outside the session, and is theirs.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

use velox_sdk::{
    AmendHook, AmendParams, AssistantMessage, HookCx, Message, NotifyLevel, PluginEntry,
    PluginError,
};

use crate::change::FileChange;
use crate::checkpoint::{Checkpoints, MAX_FILE_BYTES, MAX_SESSION_BYTES};
use crate::ledger::sha256_hex;
use crate::overwrite::overwrite;

pub(crate) struct Revert;

impl AmendHook for Revert {
    async fn amend(&self, params: AmendParams, cx: &HookCx) -> Result<(), PluginError> {
        let core = cx.core();
        let changes = changes_in(&params.discarded_entries);
        let commands = bash_commands(&params.discarded_messages);
        if changes.is_empty() && commands.is_empty() {
            return Ok(());
        }
        let images = core
            .info()
            .await?
            .session_file
            .map(|file| Checkpoints::beside(&file));
        let mut left = Left::default();
        for history in histories(&changes) {
            let verdict = restore(&history, images.as_ref()).await;
            left.note(history.path, verdict, images.as_ref());
        }
        if let Some(images) = &images {
            forget_unneeded(&changes, &left, images, core.entries().await).await;
        }
        match left.warning(&commands) {
            Some(text) => core.notify_user(NotifyLevel::Warning, text).await,
            None => Ok(()),
        }
    }
}

fn changes_in(entries: &[PluginEntry]) -> Vec<FileChange> {
    entries.iter().filter_map(FileChange::of).collect()
}

/// What a file went through in the discarded turns, from its first change to its last.
struct History {
    path: PathBuf,
    /// What the file held before the first change; `None` if the change created it.
    original: Option<String>,
    /// What the file held after the last change.
    last_written: String,
}

/// The history of each file the changes touched, in the order they first appear.
fn histories(changes: &[FileChange]) -> Vec<History> {
    let mut histories: Vec<History> = Vec::new();
    for change in changes {
        match histories.iter_mut().find(|known| known.path == change.path) {
            Some(known) => known.last_written.clone_from(&change.after_hash),
            None => histories.push(History {
                path: change.path.clone(),
                original: change.before_hash.clone(),
                last_written: change.after_hash.clone(),
            }),
        }
    }
    histories
}

/// What became of one file.
enum Verdict {
    /// It is as it was before the discarded turns.
    PutBack,
    /// It was changed, or deleted, by someone else since the session last wrote it.
    ChangedOutside,
    /// Its old content was not kept, because it was too large or the session had kept enough.
    NotKept,
    /// The file system refused. `image` is the hash of the old content when its image must stay.
    Failed {
        error: io::Error,
        image: Option<String>,
    },
}

async fn restore(history: &History, images: Option<&Checkpoints>) -> Verdict {
    let current = match tokio::fs::read(&history.path).await {
        Ok(current) => current,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Verdict::ChangedOutside,
        Err(error) => return Verdict::Failed { error, image: None },
    };
    if sha256_hex(&current) != history.last_written {
        return Verdict::ChangedOutside;
    }
    let Some(hash) = &history.original else {
        let removed = tokio::fs::remove_file(&history.path).await;
        return Verdict::after(removed, None);
    };
    match load(images, hash).await {
        Ok(Some(old)) => {
            let written = overwrite(&history.path, Some(&current), &old).await;
            Verdict::after(written, Some(hash))
        }
        Ok(None) => Verdict::NotKept,
        Err(error) => Verdict::failed(error, Some(hash)),
    }
}

impl Verdict {
    fn after(result: io::Result<()>, image: Option<&String>) -> Self {
        match result {
            Ok(()) => Self::PutBack,
            Err(error) => Self::failed(error, image),
        }
    }

    fn failed(error: io::Error, image: Option<&String>) -> Self {
        Self::Failed {
            error,
            image: image.cloned(),
        }
    }
}

async fn load(images: Option<&Checkpoints>, hash: &str) -> io::Result<Option<Vec<u8>>> {
    match images {
        Some(images) => images.load(hash).await,
        None => Ok(None),
    }
}

/// Deletes the images of the discarded changes that nothing needs any more: all but those a
/// kept change refers to, which a later amend may still need, and those of a restore that
/// failed, which the user may want to put back by hand.
///
/// When the kept changes cannot be read nothing is deleted, because what is needed is not known.
async fn forget_unneeded(
    discarded: &[FileChange],
    left: &Left,
    images: &Checkpoints,
    kept_entries: Result<Vec<PluginEntry>, PluginError>,
) {
    let Ok(kept_entries) = kept_entries else {
        return;
    };
    let mut needed: HashSet<String> = changes_in(&kept_entries)
        .into_iter()
        .filter_map(|change| change.before_hash)
        .collect();
    needed.extend(left.images.iter().cloned());
    let unneeded: HashSet<&str> = discarded
        .iter()
        .filter_map(|change| change.before_hash.as_deref())
        .filter(|hash| !needed.contains(*hash))
        .collect();
    for hash in unneeded {
        images.discard(hash).await;
    }
}

/// What the amend did not put back, and why.
#[derive(Default)]
struct Left {
    changed_outside: Vec<PathBuf>,
    not_kept: Vec<PathBuf>,
    failed: Vec<Failure>,
    /// The hashes of the images that must stay.
    images: HashSet<String>,
}

struct Failure {
    path: PathBuf,
    error: io::Error,
    /// Where the old content waits, if it does.
    image: Option<PathBuf>,
}

impl Left {
    fn note(&mut self, path: PathBuf, verdict: Verdict, images: Option<&Checkpoints>) {
        match verdict {
            Verdict::PutBack => {}
            Verdict::ChangedOutside => self.changed_outside.push(path),
            Verdict::NotKept => self.not_kept.push(path),
            Verdict::Failed { error, image } => {
                let at = image
                    .as_deref()
                    .zip(images)
                    .map(|(hash, images)| images.path_of(hash));
                self.images.extend(image);
                self.failed.push(Failure {
                    path,
                    error,
                    image: at,
                });
            }
        }
    }

    /// What to tell the user, or `None` when there is nothing to say: everything was put back
    /// and no command ran.
    fn warning(&self, commands: &[String]) -> Option<String> {
        let mut lines = Vec::new();
        if !self.changed_outside.is_empty() {
            lines.push(format!(
                "changed outside this session, so left as they are: {}",
                listed(&self.changed_outside)
            ));
        }
        if !self.not_kept.is_empty() {
            lines.push(format!(
                "not reverted, because their old content was not kept (a file over {} MiB, or a \
                 session past {} MiB of kept content): {}",
                MAX_FILE_BYTES / MIB,
                MAX_SESSION_BYTES / MIB as u64,
                listed(&self.not_kept)
            ));
        }
        for failure in &self.failed {
            let kept = failure.image.as_ref().map_or_else(String::new, |image| {
                format!("; its old content is kept at {}", image.display())
            });
            lines.push(format!(
                "could not put back {}: {}{kept}",
                failure.path.display(),
                failure.error
            ));
        }
        if !commands.is_empty() {
            lines.push(format!(
                "these commands ran and their file effects were not reverted: {}",
                commands.join(", ")
            ));
        }
        (!lines.is_empty())
            .then(|| format!("amend did not undo everything:\n  {}", lines.join("\n  ")))
    }
}

const MIB: usize = 1024 * 1024;

fn listed(paths: &[PathBuf]) -> String {
    let shown: Vec<_> = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    shown.join(", ")
}

/// The `bash` commands the discarded messages called, each shortened to a line.
fn bash_commands(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::Assistant(answer) => Some(answer),
            Message::User { .. } | Message::AgentNotice { .. } | Message::ToolResult { .. } => None,
        })
        .flat_map(AssistantMessage::tool_calls)
        .filter(|call| call.name == "bash")
        .filter_map(|call| call.args.get("command")?.as_str())
        .map(summary)
        .collect()
}

/// `command` in backticks, cut to its first line and to a length that fits a line of the
/// terminal.
fn summary(command: &str) -> String {
    const LONGEST: usize = 80;
    let first_line = command.lines().next().unwrap_or_default().trim();
    let cut = first_line.chars().count() > LONGEST || command.trim().lines().count() > 1;
    let shown: String = first_line.chars().take(LONGEST).collect();
    let ellipsis = if cut { "…" } else { "" };
    format!("`{shown}{ellipsis}`")
}
