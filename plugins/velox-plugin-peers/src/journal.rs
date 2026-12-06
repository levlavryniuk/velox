//! Shared write attribution, grouped by checkout rather than by the git common directory.

use std::fs::{File, TryLockError};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::fs::{DirBuilder, OpenOptions};
use tokio::io::AsyncWriteExt as _;
use velox_sdk::PluginError;

use crate::files::{digest, io_error};
use crate::history::FileState;

const RETENTION: Duration = Duration::from_hours(24);
/// A journal holds the start of the user's messages, so only the user may read it.
const PRIVATE_FILE: u32 = 0o600;
/// Only the user may look into a directory of journals.
const PRIVATE_DIR: u32 = 0o700;
const COLORS: [&str; 32] = [
    "teal", "amber", "azure", "blue", "bronze", "coral", "cream", "cyan", "gold", "green", "grey",
    "indigo", "ivory", "jade", "lilac", "lime", "maroon", "mint", "navy", "ochre", "olive",
    "orange", "peach", "pink", "plum", "purple", "red", "rose", "ruby", "silver", "violet",
    "white",
];
const ANIMALS: [&str; 32] = [
    "otter", "badger", "bear", "bison", "cat", "cobra", "crane", "deer", "dingo", "dove", "eagle",
    "elk", "falcon", "finch", "fox", "gecko", "hare", "heron", "ibis", "koala", "lark", "lynx",
    "mole", "newt", "owl", "panda", "puma", "raven", "seal", "swan", "tiger", "wolf",
];

#[derive(Deserialize, Serialize)]
pub(crate) struct Writer {
    pub(crate) handle: String,
    pub(crate) topic: String,
    #[serde(flatten)]
    file: FileState,
}

pub(crate) struct Journal {
    dir: Option<PathBuf>,
    /// The handle's file, locked while this session follows, so that pruning leaves it alone
    /// however long it has been since the session wrote. The lock goes when the session does.
    held: Option<File>,
}

impl Journal {
    pub(crate) async fn open(cwd: &Path, data_dir: Option<&Path>) -> Result<Self, PluginError> {
        let Some(data_dir) = data_dir else {
            return Ok(Self {
                dir: None,
                held: None,
            });
        };
        let root = repo_root(cwd).await;
        let journals = data_dir.join("journal");
        let dir = journals.join(digest(root.as_os_str().as_encoded_bytes()));
        DirBuilder::new()
            .recursive(true)
            .mode(PRIVATE_DIR)
            .create(&dir)
            .await
            .map_err(|error| io_error(&dir, &error))?;
        prune(&journals).await;
        Ok(Self {
            dir: Some(dir),
            held: None,
        })
    }

    /// Keeps `handle`'s file, making it if pruning took it, from being pruned while this journal
    /// lives. The lock is shared, so the next generation of the same session can hold the file
    /// before this one lets go.
    pub(crate) fn hold(&mut self, handle: &str) -> Result<(), PluginError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let path = dir.join(format!("{handle}.jsonl"));
        let file = File::options()
            .append(true)
            .create(true)
            .mode(PRIVATE_FILE)
            .open(&path)
            .map_err(|error| io_error(&path, &error))?;
        file.lock_shared()
            .map_err(|error| io_error(&path, &error))?;
        self.held = Some(file);
        Ok(())
    }

    pub(crate) async fn new_handle(&self) -> Result<String, PluginError> {
        for _ in 0..32 {
            let [color, animal, ..] = uuid::Uuid::new_v4().into_bytes();
            let color = COLORS
                .get(usize::from(color) % COLORS.len())
                .copied()
                .unwrap_or("teal");
            let animal = ANIMALS
                .get(usize::from(animal) % ANIMALS.len())
                .copied()
                .unwrap_or("otter");
            let handle = format!("{color}-{animal}");
            let Some(dir) = &self.dir else {
                return Ok(handle);
            };
            let path = dir.join(format!("{handle}.jsonl"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(PRIVATE_FILE)
                .open(&path)
                .await
            {
                Ok(_) => return Ok(handle),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(&path, &error)),
            }
        }
        Err(PluginError::new("could not reserve a unique Peer handle"))
    }

    pub(crate) async fn append(
        &self,
        handle: &str,
        topic: &str,
        file: &FileState,
    ) -> Result<(), PluginError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let path = dir.join(format!("{handle}.jsonl"));
        let writer = Writer {
            handle: handle.to_owned(),
            topic: topic.to_owned(),
            file: file.clone(),
        };
        let mut line =
            serde_json::to_vec(&writer).map_err(|error| PluginError::new(error.to_string()))?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(PRIVATE_FILE)
            .open(&path)
            .await
            .map_err(|error| io_error(&path, &error))?;
        file.write_all(&line)
            .await
            .map_err(|error| io_error(&path, &error))
    }

    pub(crate) async fn writers(&self) -> Vec<Writer> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let mut writers = Vec::new();
        // Attribution is optional: a broken journal must not disable change detection.
        for path in jsonl_entries(dir).await.unwrap_or_default() {
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            // Ignore an incomplete last line: another session may be appending it right now.
            for line in text.split_terminator('\n') {
                if let Ok(writer) = serde_json::from_str(line) {
                    writers.push(writer);
                }
            }
        }
        writers
    }
}

impl Writer {
    pub(crate) fn claims(&self, path: &Path, hash: &str, own_handle: &str) -> bool {
        self.handle != own_handle && self.file.path == path && self.file.fingerprint.sha256 == hash
    }
}

async fn jsonl_entries(dir: &Path) -> Result<Vec<PathBuf>, PluginError> {
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|error| io_error(dir, &error))?;
    let mut paths = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| io_error(dir, &error))?
    {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
        {
            paths.push(path);
        }
    }
    Ok(paths)
}

async fn prune(root: &Path) {
    let Ok(mut groups) = tokio::fs::read_dir(root).await else {
        return;
    };
    while let Ok(Some(group)) = groups.next_entry().await {
        if !group.file_type().await.is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        for path in jsonl_entries(&group.path()).await.unwrap_or_default() {
            let old = tokio::fs::metadata(&path)
                .await
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| SystemTime::now().duration_since(time).ok())
                .is_some_and(|age| age > RETENTION);
            if old && !held(&path) {
                tokio::fs::remove_file(&path).await.ok();
            }
        }
    }
}

/// Whether a session that is still following holds the journal at `path`.
fn held(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

async fn repo_root(cwd: &Path) -> PathBuf {
    let cwd = tokio::fs::canonicalize(cwd)
        .await
        .unwrap_or_else(|_| cwd.to_owned());
    for ancestor in cwd.ancestors() {
        if tokio::fs::symlink_metadata(ancestor.join(".git"))
            .await
            .is_ok()
        {
            return ancestor.to_owned();
        }
    }
    cwd
}
