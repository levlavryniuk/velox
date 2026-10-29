//! Shared write attribution, grouped by checkout rather than by the git common directory.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;
use velox_sdk::PluginError;

use crate::files::{digest, io_error};
use crate::history::{FileState, Fingerprint};

const RETENTION: Duration = Duration::from_hours(24);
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
    path: PathBuf,
    fingerprint: Fingerprint,
}

pub(crate) struct Journal {
    dir: Option<PathBuf>,
}

impl Journal {
    pub(crate) async fn open(cwd: &Path, data_dir: Option<&Path>) -> Result<Self, PluginError> {
        let Some(data_dir) = data_dir else {
            return Ok(Self { dir: None });
        };
        let root = repo_root(cwd).await;
        let dir = data_dir
            .join("journal")
            .join(digest(root.as_os_str().as_encoded_bytes()));
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|error| io_error(&dir, &error))?;
        let journal = Self { dir: Some(dir) };
        journal.prune().await?;
        Ok(journal)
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
            match tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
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
            path: file.path.clone(),
            fingerprint: file.fingerprint.clone(),
        };
        let mut line =
            serde_json::to_vec(&writer).map_err(|error| PluginError::new(error.to_string()))?;
        line.push(b'\n');
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .await
            .map_err(|error| io_error(&path, &error))?;
        file.write_all(&line)
            .await
            .map_err(|error| io_error(&path, &error))
    }

    pub(crate) async fn writers(&self) -> Result<Vec<Writer>, PluginError> {
        let Some(dir) = &self.dir else {
            return Ok(Vec::new());
        };
        let mut entries = tokio::fs::read_dir(dir)
            .await
            .map_err(|error| io_error(dir, &error))?;
        let mut writers = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| io_error(dir, &error))?
        {
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|extension| extension != "jsonl")
            {
                continue;
            }
            let text = match tokio::fs::read_to_string(&path).await {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(&path, &error)),
            };
            // Ignore an incomplete last line: another session may be appending it right now.
            for line in text.split_terminator('\n') {
                if let Ok(writer) = serde_json::from_str(line) {
                    writers.push(writer);
                }
            }
        }
        Ok(writers)
    }

    async fn prune(&self) -> Result<(), PluginError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let mut entries = tokio::fs::read_dir(dir)
            .await
            .map_err(|error| io_error(dir, &error))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| io_error(dir, &error))?
        {
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|extension| extension != "jsonl")
            {
                continue;
            }
            let old = entry
                .metadata()
                .await
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| SystemTime::now().duration_since(time).ok())
                .is_some_and(|age| age > RETENTION);
            if old {
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error(&path, &error)),
                }
            }
        }
        Ok(())
    }
}

impl Writer {
    pub(crate) fn claims(&self, path: &Path, hash: &str, own_handle: &str) -> bool {
        self.handle != own_handle && self.path == path && self.fingerprint.sha256 == hash
    }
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
