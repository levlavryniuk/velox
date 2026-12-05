//! Files only the user may use, for what holds their data: a session or a credential can hold
//! anything a tool printed or a login handed over.

use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;

/// Only the user may read or change the file.
pub(crate) const FILE_MODE: u32 = 0o600;

/// Only the user may look into the directory.
const DIR_MODE: u32 = 0o700;

/// Creates `dir` and whichever directories above it do not exist yet, each private to the user.
/// Those that exist are left as they are.
///
/// # Errors
///
/// Returns the I/O error of the directory that could not be created.
pub(crate) fn create_dir_all(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(DIR_MODE).create(dir)
}
