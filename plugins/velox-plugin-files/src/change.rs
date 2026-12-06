//! The ledger of what `edit` and `write` changed, which an amend reads to put it back.
//!
//! Each successful change appends a [`FileChange`] entry to the session, so the entries an amend
//! discards are exactly the changes of the turns it discards.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use velox_sdk::{CoreHandle, NotifyLevel, PluginEntry, PluginError};

use crate::checkpoint::Checkpoints;
use crate::ledger::{Seen, sha256_hex};

/// The kind of the session entry that records a [`FileChange`].
pub(crate) const KIND: &str = "file_change";

/// One change of one file, as the session records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileChange {
    /// The absolute path the session knows the file by.
    pub(crate) path: PathBuf,
    /// The SHA-256 of what the file held before, or `None` when the change created it. The
    /// content itself is a before-image, if it was small enough to keep.
    pub(crate) before_hash: Option<String>,
    /// The SHA-256 of what the file held after.
    pub(crate) after_hash: String,
}

impl FileChange {
    /// The change recorded by `entry`, if it records one.
    pub(crate) fn of(entry: &PluginEntry) -> Option<Self> {
        if entry.kind != KIND {
            return None;
        }
        serde_json::from_value(entry.data.clone()).ok()
    }
}

/// Records that a tool changed the file `now`, which held `before` until then (`None` if there
/// was no file): keeps the old content and writes the entry.
///
/// The entry is written even when the old content could not be kept, as it is when the content
/// is too big to keep, so that an amend knows the file changed and can say it could not put it
/// back.
///
/// The change is already made, so a failure here does not fail the tool. It tells the user
/// instead, because the file can no longer be put back by an amend.
pub(crate) async fn record(core: &CoreHandle, before: Option<&[u8]>, now: &Seen) {
    let change = FileChange {
        path: now.path().to_path_buf(),
        before_hash: before.map(sha256_hex),
        after_hash: now.sha256().to_owned(),
    };
    let kept = match before {
        Some(content) => keep_before(core, content).await,
        None => Ok(()),
    };
    let written = append(core, &change).await;
    if let Err(problem) = kept.and(written) {
        let warning = format!(
            "{} was changed, but an amend will not be able to put it back: {}",
            now.path().display(),
            problem.message
        );
        // If the user cannot be told either, nobody is left to tell.
        core.notify_user(NotifyLevel::Warning, warning).await.ok();
    }
}

async fn append(core: &CoreHandle, change: &FileChange) -> Result<(), PluginError> {
    let data = serde_json::to_value(change)
        .map_err(|error| PluginError::new(format!("the change was not encoded: {error}")))?;
    core.append_entry(KIND, data).await
}

/// Keeps `content` beside the session, when the session has a file to be beside.
async fn keep_before(core: &CoreHandle, content: &[u8]) -> Result<(), PluginError> {
    let Some(session_file) = core.info().await?.session_file else {
        return Ok(());
    };
    Checkpoints::beside(&session_file)
        .keep(content)
        .await
        .map_err(|error| PluginError::new(format!("its old content was not saved: {error}")))
}

#[cfg(test)]
mod tests {
    use super::{FileChange, KIND};
    use velox_sdk::PluginEntry;

    #[test]
    fn a_change_survives_the_session_file_as_the_entry_it_is_written_as() {
        let created = FileChange {
            path: "/work/a.txt".into(),
            before_hash: None,
            after_hash: "ff".to_owned(),
        };
        let replaced = FileChange {
            before_hash: Some("aa".to_owned()),
            ..created.clone()
        };

        for change in [created, replaced] {
            let entry = PluginEntry {
                kind: KIND.to_owned(),
                data: serde_json::to_value(&change).unwrap(),
            };
            let stored = serde_json::to_string(&entry).unwrap();
            let read: PluginEntry = serde_json::from_str(&stored).unwrap();
            assert_eq!(FileChange::of(&read), Some(change));
        }
    }

    #[test]
    fn an_entry_of_another_kind_is_not_a_change() {
        let entry = PluginEntry {
            kind: "note".to_owned(),
            data: serde_json::json!({ "path": "/a", "before_hash": null, "after_hash": "ff" }),
        };

        assert_eq!(FileChange::of(&entry), None);
    }
}
