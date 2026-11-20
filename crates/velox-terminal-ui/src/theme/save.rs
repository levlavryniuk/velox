//! Saving the theme the user picked: `extends` in `theme.toml` is set to the bundled theme, and
//! nothing else in the file is touched.
//!
//! The file is read, edited in memory and replaced in two steps, so that a file somebody else
//! changed in between is noticed, not overwritten.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use super::file::{self, ThemeError};

/// What a new theme file is created with: the usual mode of a config file.
const NEW_FILE_MODE: u32 = 0o644;

/// Why a picked theme could not be saved.
#[derive(Debug)]
pub enum PinError {
    /// The file is not a valid theme file, or cannot be read. It was left as it is.
    Invalid(ThemeError),
    /// The file changed after it was read, and was left as it is, so that the change is not lost.
    Changed {
        /// The file.
        path: PathBuf,
    },
    /// The file could not be written. It was left as it is.
    Write {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
}

impl fmt::Display for PinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => write!(f, "the theme was not saved:\n{error}"),
            Self::Changed { path } => write!(
                f,
                "the theme was not saved: {} changed meanwhile, and was left as it is. \
                 Choose again to retry",
                path.display()
            ),
            Self::Write { path, source } => write!(
                f,
                "the theme was not saved: could not write {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for PinError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Invalid(error) => Some(error),
            Self::Write { source, .. } => Some(source),
            Self::Changed { .. } => None,
        }
    }
}

impl From<ThemeError> for PinError {
    fn from(error: ThemeError) -> Self {
        Self::Invalid(error)
    }
}

/// The theme file as it is to be once a theme is pinned: read and edited, and not yet written.
#[derive(Debug)]
pub(super) struct Edit {
    /// The file that is written: where a symlink at the theme's path leads.
    target: PathBuf,
    /// What the file held when it was read; `None` when it was not there yet.
    before: Option<String>,
    /// What it is to hold.
    pub(super) after: String,
}

impl Edit {
    /// Reads the theme file at `path` and sets its `extends` to `id`.
    ///
    /// # Errors
    ///
    /// Returns [`PinError::Invalid`] when the file cannot be read or is not a valid theme file.
    pub(super) fn of(path: &Path, id: &str) -> Result<Self, PinError> {
        // A symlink into a dotfiles repo is followed, so that it stays one.
        let target = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let before = read(&target, path)?;
        let after = file::with_extends(before.as_deref().unwrap_or_default(), path, id)?;
        Ok(Self {
            target,
            before,
            after,
        })
    }

    /// Replaces the file, and the directories above it when they do not exist yet, with what it
    /// is to hold: written beside it and renamed over it, so a failed write never leaves half a
    /// file.
    ///
    /// # Errors
    ///
    /// Returns [`PinError::Changed`] when the file is not what it was when it was read, and
    /// [`PinError::Write`] when it cannot be replaced.
    pub(super) fn commit(&self) -> Result<(), PinError> {
        if read(&self.target, &self.target)? != self.before {
            return Err(PinError::Changed {
                path: self.target.clone(),
            });
        }
        self.replace_target().map_err(|source| PinError::Write {
            path: self.target.clone(),
            source,
        })
    }

    fn replace_target(&self) -> io::Result<()> {
        let directory = match self.target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            Some(_) | None => Path::new("."),
        };
        fs::create_dir_all(directory)?;
        let mode = match fs::metadata(&self.target) {
            Ok(existing) => existing.permissions().mode(),
            Err(_) => NEW_FILE_MODE,
        };
        let mut scratch = NamedTempFile::new_in(directory)?;
        scratch.write_all(self.after.as_bytes())?;
        scratch
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
        scratch.persist(&self.target).map_err(|error| error.error)?;
        Ok(())
    }
}

/// What the file at `target` holds, or `None` when it is not there. `shown` names it in an
/// error.
fn read(target: &Path, shown: &Path) -> Result<Option<String>, ThemeError> {
    match fs::read_to_string(target) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ThemeError::Read {
            path: shown.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn pin(path: &Path, id: &str) -> Result<String, PinError> {
        let edit = Edit::of(path, id)?;
        edit.commit()?;
        Ok(fs::read_to_string(&edit.target).unwrap())
    }

    #[test]
    fn a_missing_file_is_created_with_the_directories_above_it() {
        let dir = dir();
        let path = dir.path().join("config/velox/theme.toml");

        let saved = pin(&path, "nord").unwrap();

        assert_eq!(saved, "extends = \"nord\"\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            NEW_FILE_MODE
        );
    }

    #[test]
    fn only_extends_changes_and_the_comments_overrides_and_spacing_stay() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        let source = "extends = \"catppuccin\"   # my family\n\n\
                      # my own accent\n[colors]\naccent   =  \"#ff0000\"   # red\nborder = 238\n";
        fs::write(&path, source).unwrap();

        let saved = pin(&path, "catppuccin-latte").unwrap();

        assert_eq!(
            saved,
            source.replace("\"catppuccin\"", "\"catppuccin-latte\"")
        );
    }

    #[test]
    fn a_file_without_extends_gets_one_and_keeps_the_rest() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        fs::write(&path, "[colors]\naccent = \"#ff0000\" # red\n").unwrap();

        let saved = pin(&path, "gruvbox-light").unwrap();

        assert_eq!(
            saved,
            "extends = \"gruvbox-light\"\n[colors]\naccent = \"#ff0000\" # red\n"
        );
    }

    #[test]
    fn an_invalid_file_is_not_touched_and_the_error_has_its_place() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        let source = "[colors]\naccent = \"#12\"\n";
        fs::write(&path, source).unwrap();

        let error = pin(&path, "nord").unwrap_err();

        assert!(matches!(error, PinError::Invalid(_)), "{error}");
        assert!(
            error.to_string().contains("theme.toml:2:10: `accent`"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }

    #[test]
    fn a_file_that_changed_since_it_was_read_is_not_overwritten() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        fs::write(&path, "[colors]\naccent = \"#ff0000\"\n").unwrap();
        let edit = Edit::of(&path, "nord").unwrap();
        let theirs = "[colors]\naccent = \"#00ff00\"\nerror = 1\n";
        fs::write(&path, theirs).unwrap();

        let error = edit.commit().unwrap_err();

        assert!(matches!(error, PinError::Changed { .. }), "{error}");
        assert!(error.to_string().contains("Choose again"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
    }

    #[test]
    fn a_file_that_appeared_since_it_was_missing_is_not_overwritten() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        let edit = Edit::of(&path, "nord").unwrap();
        fs::write(&path, "[colors]\ntext = 7\n").unwrap();

        assert!(matches!(edit.commit(), Err(PinError::Changed { .. })));
        assert_eq!(fs::read_to_string(&path).unwrap(), "[colors]\ntext = 7\n");
    }

    #[test]
    fn a_symlink_is_followed_and_stays_a_symlink() {
        let dir = dir();
        let dotfiles = dir.path().join("dotfiles");
        fs::create_dir(&dotfiles).unwrap();
        let real = dotfiles.join("theme.toml");
        fs::write(&real, "# mine\nextends = \"nord\"\n").unwrap();
        let link = dir.path().join("theme.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        pin(&link, "one-light").unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::read_to_string(&real).unwrap(),
            "# mine\nextends = \"one-light\"\n"
        );
    }

    #[test]
    fn the_mode_of_the_file_is_kept() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        pin(&path, "nord").unwrap();

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_failed_write_leaves_the_file_and_no_scratch_file_when_the_directory_is_read_only() {
        let dir = dir();
        let path = dir.path().join("theme.toml");
        let source = "extends = \"nord\"\n";
        fs::write(&path, source).unwrap();
        let edit = Edit::of(&path, "one-light").unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();

        let result = edit.commit();

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let error = result.unwrap_err();
        assert!(matches!(error, PinError::Write { .. }), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }
}
