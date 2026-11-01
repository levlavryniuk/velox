//! What this session has seen of each file, so `edit` and `write` can refuse to overwrite work
//! the model never read.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::UNIX_EPOCH;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use velox_sdk::{EventCx, EventKind, Observer, PluginEvent, ToolError};

/// A file's state at one moment: enough for a later look to tell whether it changed.
///
/// Whether a file changed is decided by its content alone. The size and modification time are
/// published for a cheap check before hashing; the modification time is read just after the
/// content was taken, so a change in between can show as a newer time than the hash is of.
#[derive(Debug, Clone)]
pub(crate) struct Fingerprint {
    size: usize,
    /// Nanoseconds since the Unix epoch, when the file system says and it fits.
    modified_ns: Option<u64>,
    /// Lowercase hex SHA-256 of the content.
    sha256: String,
}

impl Fingerprint {
    /// The fingerprint of `path` holding `content`.
    async fn of(path: &Path, content: &[u8]) -> Self {
        let modified = tokio::fs::metadata(path)
            .await
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        Self {
            size: content.len(),
            modified_ns: modified.and_then(|age| u64::try_from(age.as_nanos()).ok()),
            sha256: sha256_hex(content),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "size": self.size,
            "modified_ns": self.modified_ns,
            "sha256": self.sha256,
        })
    }

    fn matches(&self, content: &[u8]) -> bool {
        self.sha256 == sha256_hex(content)
    }
}

pub(crate) fn sha256_hex(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            // Writing to a String cannot fail.
            write!(hex, "{byte:02x}").ok();
            hex
        })
}

/// A file as this session now knows it, as published in a tool result's `details`.
pub(crate) struct Seen {
    path: PathBuf,
    fingerprint: Fingerprint,
}

impl Seen {
    /// The absolute path the session knows the file by.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The hash of the content the session now knows the file to hold.
    pub(crate) fn sha256(&self) -> &str {
        &self.fingerprint.sha256
    }

    /// The `details` of a tool result: the tool's own `fields`, the absolute path the session
    /// knows the file by, and its fingerprint.
    pub(crate) fn details(&self, fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        let mut details: Map<String, Value> = fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        details.insert("path".to_owned(), self.path.to_string_lossy().into());
        details.insert("fingerprint".to_owned(), self.fingerprint.to_json());
        Value::Object(details)
    }
}

/// The files this session has read or written, and what they held when it did. Reading any part
/// of a file counts as having read all of it.
///
/// Cheap to clone: every tool of the plugin shares one ledger. It forgets everything when a
/// session starts, so a resumed or amended session reads again before changing anything.
#[derive(Clone, Default)]
pub(crate) struct Ledger {
    files: Arc<Mutex<HashMap<PathBuf, Fingerprint>>>,
}

impl Ledger {
    /// Notes that the session saw `content` in the file at `path`: it just read it, or wrote it.
    pub(crate) async fn record(&self, path: &Path, content: &[u8]) -> Seen {
        let path = identify(path).await;
        let fingerprint = Fingerprint::of(&path, content).await;
        self.files().insert(path.clone(), fingerprint.clone());
        Seen { path, fingerprint }
    }

    /// Succeeds only when `current`, what the file at `path` holds now, is what the session last
    /// saw there; a change to it is allowed then and not otherwise.
    pub(crate) async fn ensure_current(
        &self,
        path: &Path,
        current: &[u8],
    ) -> Result<(), ToolError> {
        let known = identify(path).await;
        let shown = path.display();
        match self.files().get(&known) {
            None => Err(ToolError::new(format!(
                "{shown} has not been read in this session; `read` it before changing it"
            ))),
            Some(seen) if !seen.matches(current) => Err(ToolError::new(format!(
                "{shown} changed since you last read it; `read` it again before changing it"
            ))),
            Some(_) => Ok(()),
        }
    }

    fn files(&self) -> MutexGuard<'_, HashMap<PathBuf, Fingerprint>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The one name a file goes by however it was spelled: absolute, with symlinks resolved when the
/// file exists.
async fn identify(path: &Path) -> PathBuf {
    match tokio::fs::canonicalize(path).await {
        Ok(resolved) => resolved,
        Err(_) => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

impl Observer for Ledger {
    const EVENTS: &'static [EventKind] = &[EventKind::SessionStart];

    fn observe(&self, _event: &PluginEvent, _cx: &EventCx) -> impl Future<Output = ()> + Send {
        self.files().clear();
        std::future::ready(())
    }
}
