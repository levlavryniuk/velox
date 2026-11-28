//! Changing a file in place without losing it to a write that fails partway.

use std::fs::File;
use std::io::{self, Seek as _, Write as _};
use std::path::Path;

/// Makes the file at `path` hold `content`. `before` is what it holds now, or `None` when there
/// is no file there yet.
///
/// The file is written in place rather than replaced, so it stays the same file: its inode, hard
/// links, owner and mode are kept. A write that fails partway (a full disk, a quota) would leave
/// it empty or cut short, so `before` is written back, or the file this call created is removed,
/// before the error is returned.
///
/// # Errors
///
/// Returns the error of the write, which also says so when putting `before` back failed too.
pub(crate) async fn overwrite(
    path: &Path,
    before: Option<&[u8]>,
    content: &[u8],
) -> io::Result<()> {
    let path = path.to_path_buf();
    let before = before.map(<[u8]>::to_vec);
    let content = content.to_vec();
    tokio::task::spawn_blocking(move || overwrite_blocking(&path, before.as_deref(), &content))
        .await
        .map_err(io::Error::other)?
}

fn overwrite_blocking(path: &Path, before: Option<&[u8]>, content: &[u8]) -> io::Result<()> {
    // Opening truncates only when it succeeds, so an open that fails has changed nothing.
    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    let Err(error) = fill(&mut file, content) else {
        return Ok(());
    };
    let undone = match before {
        Some(before) => file.set_len(0).and_then(|()| fill(&mut file, before)),
        None => std::fs::remove_file(path),
    };
    Err(match undone {
        Ok(()) => error,
        Err(undo) => not_undone(&error, &undo, path),
    })
}

/// Writes `content` from the start of `file`, synced so that a disk that is full or over quota
/// says so now rather than when the file is closed.
fn fill(file: &mut File, content: &[u8]) -> io::Result<()> {
    file.rewind()?;
    file.write_all(content)?;
    file.sync_data()
}

fn not_undone(error: &io::Error, undo: &io::Error, path: &Path) -> io::Error {
    let message = format!(
        "{error}, and its old content could not be put back either ({undo}): {} may be \
         incomplete",
        path.display()
    );
    io::Error::new(error.kind(), message)
}
