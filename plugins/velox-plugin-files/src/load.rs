//! Loading a file for a tool, after its metadata says that loading it is safe.
//!
//! A device or a FIFO never ends or never answers, and a huge log would be held whole in memory,
//! so the tools only load regular files of at most [`MAX_FILE_BYTES`].

use std::fs::{FileType, Metadata};
use std::io::ErrorKind;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;

use velox_sdk::ToolError;

use crate::io_error;

/// The largest file the tools load. `read` returns far less text than this, but it counts the
/// lines of the whole file.
const MAX_FILE_BYTES: u64 = 16 * MIB;

const MIB: u64 = 1024 * 1024;

/// What the file at `path` holds, or `None` when there is nothing at `path`.
///
/// # Errors
///
/// Refuses a path that holds anything but a regular file, and a file over [`MAX_FILE_BYTES`],
/// without opening it, saying what to do instead. Fails when the file cannot be read.
pub(crate) async fn load(path: &Path) -> Result<Option<Vec<u8>>, ToolError> {
    let metadata = match tokio::fs::metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("read", path, &error)),
    };
    ensure_loadable(path, &metadata)?;
    tokio::fs::read(path)
        .await
        .map(Some)
        .map_err(|error| io_error("read", path, &error))
}

/// What the file at `path` holds, as [`load`] gives it, failing when there is nothing there.
///
/// # Errors
///
/// As [`load`], and when there is nothing at `path`.
pub(crate) async fn load_existing(path: &Path) -> Result<Vec<u8>, ToolError> {
    load(path).await?.ok_or_else(|| {
        ToolError::new(format!(
            "cannot read {}: there is no such file",
            path.display()
        ))
    })
}

fn ensure_loadable(path: &Path, metadata: &Metadata) -> Result<(), ToolError> {
    let path = path.display();
    if metadata.is_dir() {
        return Err(ToolError::new(format!(
            "{path} is a directory, not a file: list it with a shell command such as `ls`"
        )));
    }
    if !metadata.is_file() {
        return Err(ToolError::new(format!(
            "{path} is {}, not a regular file, so it cannot be opened as one",
            special_kind(metadata.file_type())
        )));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(ToolError::new(format!(
            "{path} is {} MiB, more than the {} MiB a file may hold to be opened whole: work \
             with it through shell commands instead, such as `grep`, `head`, `tail` or `sed -n` \
             to look at a part of it",
            metadata.len().div_ceil(MIB),
            MAX_FILE_BYTES / MIB,
        )));
    }
    Ok(())
}

/// What a file that is neither a regular file nor a directory is, with its article.
fn special_kind(file_type: FileType) -> &'static str {
    if file_type.is_fifo() {
        "a FIFO"
    } else if file_type.is_socket() {
        "a socket"
    } else if file_type.is_char_device() || file_type.is_block_device() {
        "a device"
    } else {
        "a special file"
    }
}
