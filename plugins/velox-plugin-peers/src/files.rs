//! Stat before hashing; content, rather than timestamps, decides whether a file changed.

use std::fmt::Write as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};
use velox_sdk::PluginError;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    size: u64,
    modified_ns: Option<u128>,
    #[cfg(unix)]
    inode: u64,
}

impl Stamp {
    pub(crate) async fn of(path: &Path) -> Result<Option<Self>, PluginError> {
        let metadata = match tokio::fs::metadata(path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(path, &error)),
        };
        Ok(Some(Self {
            size: metadata.len(),
            modified_ns: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|age| age.as_nanos()),
            #[cfg(unix)]
            inode: {
                use std::os::unix::fs::MetadataExt as _;
                metadata.ino()
            },
        }))
    }
}

pub(crate) async fn hash(path: &Path) -> Result<Option<String>, PluginError> {
    match tokio::fs::read(path).await {
        Ok(content) => Ok(Some(digest(&content))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, &error)),
    }
}

pub(crate) fn digest(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            write!(hex, "{byte:02x}").ok();
            hex
        })
}

pub(crate) fn io_error(path: &Path, error: &std::io::Error) -> PluginError {
    PluginError::new(format!("{}: {error}", path.display()))
}
