//! Replacing a file whole, so that a reader never sees half of it and a failed write never
//! leaves half of it.

use std::fs::{self, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use tempfile::NamedTempFile;

use crate::private;

/// The permissions a replaced file is left with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMode {
    /// Those the file had, or these when it is created.
    KeptOr(u32),
    /// These, whatever the file had.
    Exactly(u32),
}

impl FileMode {
    /// For a file the user may edit by hand, such as a config file: the mode it has, or the
    /// usual mode of a config file when it is created.
    pub const CONFIG: Self = Self::KeptOr(0o644);

    /// For a file only the user may read or change, whatever mode it had.
    pub const PRIVATE: Self = Self::Exactly(private::FILE_MODE);

    fn for_file(self, path: &Path) -> u32 {
        match self {
            Self::Exactly(mode) => mode,
            Self::KeptOr(new) => fs::metadata(path).map_or(new, |kept| kept.permissions().mode()),
        }
    }
}

/// Replaces the file at `path` with `contents`, creating it and the directories above it when
/// they do not exist yet.
///
/// The contents are written to a scratch file of a unique name beside it, synced and renamed over
/// it, so writers in other processes never share a scratch file and a reader sees either the old
/// file or the new one. The directory is synced too, so the new file survives a crash. A symlink
/// at `path` is replaced, not followed.
///
/// # Errors
///
/// Returns the I/O error of the step that failed. The file is then as it was, and no scratch
/// file is left behind.
pub fn replace_file(path: &Path, contents: &[u8], mode: FileMode) -> io::Result<()> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        Some(_) | None => Path::new("."),
    };
    fs::create_dir_all(directory)?;
    let mode = mode.for_file(path);
    let mut scratch = NamedTempFile::new_in(directory)?;
    scratch
        .as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    scratch.write_all(contents)?;
    scratch.as_file().sync_all()?;
    scratch.persist(path).map_err(|error| error.error)?;
    File::open(directory)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_missing_file_is_created_with_the_directories_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/file");

        replace_file(&path, b"new", FileMode::KeptOr(0o640)).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(mode_of(&path), 0o640);
    }

    #[test]
    fn the_mode_is_kept_or_forced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o604)).unwrap();

        replace_file(&path, b"kept", FileMode::KeptOr(0o644)).unwrap();
        assert_eq!(mode_of(&path), 0o604);

        replace_file(&path, b"forced", FileMode::Exactly(0o600)).unwrap();
        assert_eq!(mode_of(&path), 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"forced");
    }

    #[test]
    fn writers_at_once_each_leave_a_whole_file_and_no_scratch_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let versions: Vec<Vec<u8>> = (0..8u8).map(|n| vec![n; 64 * 1024]).collect();

        std::thread::scope(|scope| {
            for version in &versions {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        replace_file(path, version, FileMode::KeptOr(0o644)).unwrap();
                    }
                });
            }
        });

        assert!(versions.contains(&fs::read(&path).unwrap()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
