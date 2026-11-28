//! What plugins keep beside a session file: a directory named like it, with an extension of the
//! plugin's own (`<session>.checkpoints`, `<session>.web`), so it goes away with the session.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;

/// Gives the session at `fork` what plugins keep beside `original`: each directory named like
/// `original` gets a counterpart named like `fork` with the same files, hard-linked where the
/// file system allows and copied where it does not.
///
/// Plugins write a kept file once, or replace it whole, and never change it in place, so a file
/// the two sessions share stays as each of them knows it.
///
/// Only directories are shared: a file beside the session, such as the TUI's draft, belongs to
/// the session that wrote it. What cannot be shared is left out; a plugin that then lacks it says
/// so when it needs it, as it would for anything else it did not keep.
pub(super) fn share(original: &Path, fork: &Path) {
    let (Some(directory), Some(stem)) = (original.parent(), original.file_stem()) else {
        return;
    };
    let prefix = format!("{}.", stem.to_string_lossy());
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(extension) = name.strip_prefix(&prefix) else {
            continue;
        };
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            share_directory(&entry.path(), &fork.with_extension(extension)).ok();
        }
    }
}

/// Makes `to` hold what `from` holds, with `from`'s permissions.
fn share_directory(from: &Path, to: &Path) -> io::Result<()> {
    let mode = fs::metadata(from)?.permissions().mode();
    DirBuilder::new().mode(mode).create(to)?;
    for entry in fs::read_dir(from)?.filter_map(Result::ok) {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let shared = match kind {
            kind if kind.is_dir() => share_directory(&source, &target),
            kind if kind.is_file() => {
                fs::hard_link(&source, &target).or_else(|_| fs::copy(&source, &target).map(drop))
            }
            _ => Ok(()),
        };
        // One file that cannot be shared does not keep the others from it.
        shared.ok();
    }
    Ok(())
}
