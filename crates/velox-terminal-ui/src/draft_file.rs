//! The draft as a file for the user's editor to change, and what to make of it once the editor
//! has exited.
//!
//! The file lives in a private directory of its own under the OS temporary directory. It is
//! removed when the draft came back (changed or not), and kept, with its path reported, when it
//! holds something the user may want and the draft did not come back.

use std::fmt::{self, Write as _};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use tempfile::TempDir;

use crate::external_editor::EditorCommand;

/// What the file is called, which an editor may pick its syntax by.
const FILE_NAME: &str = "draft.md";

/// What the draft was before the editor was run, kept beside the editor's file when the terminal
/// could not be given back.
const ORIGINAL_FILE_NAME: &str = "original.md";

/// Only the user may read or change the file.
const PRIVATE: u32 = 0o600;

/// Only the user may look into the directory.
const PRIVATE_DIR: u32 = 0o700;

/// The draft, exported to a file.
pub(crate) struct DraftFile {
    dir: TempDir,
    path: PathBuf,
    /// What the file held when the editor was started.
    exported: String,
}

/// What came of running the editor on a [`DraftFile`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The text the user changed the draft into; `None` when it is to stay as it was.
    pub(crate) replacement: Option<String>,
    /// Why the draft is as it was, when the editor did not hand back a draft.
    pub(crate) failure: Option<String>,
    /// A problem with the leftovers, which does not change what happened to the draft.
    pub(crate) warning: Option<String>,
}

impl DraftFile {
    /// Exports `text`, as it is. The error is the message to show the user.
    pub(crate) fn create(text: &str) -> Result<Self, String> {
        let dir = tempfile::Builder::new()
            .prefix("velox-draft-")
            .permissions(fs::Permissions::from_mode(PRIVATE_DIR))
            .tempdir()
            .map_err(|error| {
                format!(
                    "Cannot open external editor: could not make a temporary directory: {error}"
                )
            })?;
        let path = dir.path().join(FILE_NAME);
        if let Err(error) = write_private(&path, text) {
            return Err(abandon(dir, &path, &error));
        }
        Ok(Self {
            dir,
            path,
            exported: text.to_owned(),
        })
    }

    /// The file, for the editor to be run on.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Takes the file as the editor left it, once `editor` exited with `exit`.
    pub(crate) fn settle(self, editor: &EditorCommand, exit: io::Result<ExitStatus>) -> Settled {
        let program = editor.program();
        let mut settled = Settled::default();
        match exit {
            Err(error) => {
                settled.failure = Some(format!("Cannot run the editor `{program}`: {error}."));
            }
            Ok(status) if !status.success() => {
                settled.failure = Some(format!(
                    "The editor `{program}` ended with {status}, so the draft is as it was."
                ));
            }
            Ok(_) => match self.candidate() {
                Ok(Candidate::Unchanged) => {}
                Ok(Candidate::Changed(text)) => settled.replacement = Some(text),
                Err(unusable) => {
                    settled.failure = Some(format!(
                        "The draft is as it was: the editor's file {unusable}."
                    ));
                }
            },
        }
        match &mut settled.failure {
            Some(failure) if self.holds_edits() => {
                write!(failure, " Your edits are kept in {}.", self.keep()).ok();
            }
            Some(_) | None => settled.warning = self.remove(),
        }
        settled
    }

    /// Keeps the draft as it was and whatever the editor left of it for the user to get at, and
    /// says where they are, or that the draft could not be kept. For when the terminal could not
    /// be given back, so that nothing is read and nothing is lost.
    pub(crate) fn retain(self) -> String {
        let original = write_private(&self.dir.path().join(ORIGINAL_FILE_NAME), &self.exported);
        let dir = self.dir.keep();
        let left = dir.join(FILE_NAME).display().to_string();
        match original {
            Ok(()) => format!(
                "The draft as it was is kept in {}, and what the editor left of it in {left}.",
                dir.join(ORIGINAL_FILE_NAME).display()
            ),
            Err(error) => format!(
                "The draft as it was could not be kept ({error}); what the editor left of it is \
                 in {left}."
            ),
        }
    }

    /// Keeps the file, and says where it is.
    fn keep(self) -> String {
        self.dir.keep().join(FILE_NAME).display().to_string()
    }

    /// What the editor left in the file, as a draft.
    fn candidate(&self) -> Result<Candidate, Unusable> {
        let bytes = fs::read(&self.path).map_err(Unusable::Unreadable)?;
        let text = String::from_utf8(bytes).map_err(|_| Unusable::NotUtf8)?;
        let text = text
            .strip_prefix('\u{feff}')
            .unwrap_or(&text)
            .replace("\r\n", "\n");
        if let Some(control) = text
            .chars()
            .find(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(Unusable::Control(control));
        }
        Ok(if text == self.exported {
            Candidate::Unchanged
        } else {
            Candidate::Changed(text)
        })
    }

    /// Whether the file holds anything but what was exported, or cannot be told.
    fn holds_edits(&self) -> bool {
        match fs::read(&self.path) {
            Ok(bytes) => bytes != self.exported.as_bytes(),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Deletes the file and its directory; a warning says what is left if that fails.
    fn remove(self) -> Option<String> {
        let dir = self.dir.path().to_owned();
        self.dir.close().err().map(|error| {
            format!(
                "Could not remove the temporary directory {}: {error}.",
                dir.display()
            )
        })
    }
}

/// Writes `text` to a new file only the user can use.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// Gives up on `dir`, where writing `path` failed with `error`. What was written, if anything,
/// is kept.
fn abandon(dir: TempDir, path: &Path, error: &io::Error) -> String {
    let leftover = if path.exists() {
        format!(
            " What was written is kept in {}.",
            dir.keep().join(FILE_NAME).display()
        )
    } else {
        // An empty directory is of no use to anyone; if it stays, it was no worse than before.
        dir.close().ok();
        String::new()
    };
    format!("Cannot open external editor: could not write the draft to a file: {error}.{leftover}")
}

/// What the editor made of the draft.
enum Candidate {
    Unchanged,
    Changed(String),
}

/// Why the file the editor left cannot be the draft.
enum Unusable {
    Unreadable(io::Error),
    NotUtf8,
    Control(char),
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(error) => write!(f, "could not be read ({error})"),
            Self::NotUtf8 => f.write_str("is not valid UTF-8"),
            Self::Control(control) => {
                write!(
                    f,
                    "holds a control character (U+{:04X})",
                    u32::from(*control)
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;
    use crate::external_editor::EditorEnv;

    fn editor() -> EditorCommand {
        EditorEnv {
            visual: Some("ed".to_owned()),
            editor: None,
        }
        .command()
        .unwrap()
    }

    fn exited(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    /// What `exported` becomes when the editor leaves `left` in the file and exits successfully.
    fn settle(exported: &str, left: &[u8]) -> Settled {
        let file = DraftFile::create(exported).unwrap();
        fs::write(file.path(), left).unwrap();
        file.settle(&editor(), Ok(exited(0)))
    }

    fn replaced(exported: &str, left: &[u8]) -> Option<String> {
        settle(exported, left).replacement
    }

    #[test]
    fn the_text_is_exported_as_it_is_without_a_final_newline_added() {
        let file = DraftFile::create("no newline").unwrap();

        assert_eq!(fs::read(file.path()).unwrap(), b"no newline");
    }

    #[test]
    fn a_file_left_as_exported_is_not_a_change() {
        assert_eq!(settle("same\n", b"same\n"), Settled::default());
    }

    #[test]
    fn tabs_whitespace_and_a_final_newline_are_kept() {
        assert_eq!(
            replaced("x", b"\tindented  \n\n"),
            Some("\tindented  \n\n".to_owned())
        );
    }

    #[test]
    fn crlf_becomes_lf_and_a_leading_byte_order_mark_goes() {
        assert_eq!(
            replaced("x", b"\xef\xbb\xbfone\r\ntwo\r\n"),
            Some("one\ntwo\n".to_owned())
        );
    }

    #[test]
    fn a_file_that_is_only_a_crlf_change_of_the_export_is_not_a_change() {
        assert_eq!(replaced("one\ntwo", b"one\r\ntwo"), None);
    }

    #[test]
    fn an_empty_file_is_a_changed_draft() {
        assert_eq!(replaced("something", b""), Some(String::new()));
    }

    #[test]
    fn a_lone_carriage_return_is_a_control_character() {
        let settled = settle("x", b"a\rb");

        assert!(
            settled.failure.unwrap().contains("U+000D"),
            "a lone CR is not a line ending"
        );
    }

    #[test]
    fn a_file_that_cannot_be_used_is_kept_and_its_path_reported() {
        let settled = settle("x", b"\xff");

        let failure = settled.failure.unwrap();
        assert!(failure.contains("is not valid UTF-8"), "{failure}");
        let kept = failure
            .rsplit_once("kept in ")
            .unwrap()
            .1
            .trim_end_matches('.');
        assert_eq!(fs::read(kept).unwrap(), b"\xff");
        fs::remove_dir_all(Path::new(kept).parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_exit_keeps_what_was_saved_and_drops_what_was_not() {
        let saved = DraftFile::create("x").unwrap();
        fs::write(saved.path(), "edited").unwrap();
        let untouched = DraftFile::create("x").unwrap();
        let untouched_dir = untouched.path().parent().unwrap().to_owned();

        let kept = saved.settle(&editor(), Ok(exited(1)));
        let dropped = untouched.settle(&editor(), Ok(exited(1)));

        assert!(kept.failure.unwrap().contains("Your edits are kept in"));
        assert!(!dropped.failure.unwrap().contains("kept in"));
        assert!(!untouched_dir.exists());
    }

    #[test]
    fn the_draft_as_it_was_and_what_the_editor_left_are_both_kept_for_the_user() {
        let file = DraftFile::create("original").unwrap();
        fs::write(file.path(), "edited").unwrap();
        let dir = file.path().parent().unwrap().to_owned();

        let kept = file.retain();

        assert!(kept.contains(&dir.join("original.md").display().to_string()));
        assert_eq!(
            fs::read_to_string(dir.join("original.md")).unwrap(),
            "original"
        );
        assert_eq!(fs::read_to_string(dir.join("draft.md")).unwrap(), "edited");
        assert_eq!(
            fs::metadata(dir.join("original.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            PRIVATE
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_draft_that_cannot_be_kept_is_said_so_and_the_editors_file_is_still_kept() {
        let file = DraftFile::create("original").unwrap();
        let dir = file.path().parent().unwrap().to_owned();
        // Nothing can be created in a directory without write permission.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();

        let kept = file.retain();

        fs::set_permissions(&dir, fs::Permissions::from_mode(PRIVATE_DIR)).unwrap();
        assert!(kept.contains("could not be kept"), "{kept}");
        assert!(
            kept.contains(&dir.join("draft.md").display().to_string()),
            "{kept}"
        );
        assert!(!dir.join("original.md").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_directory_is_removed_when_the_draft_came_back() {
        let file = DraftFile::create("x").unwrap();
        let dir = file.path().parent().unwrap().to_owned();
        fs::write(file.path(), "y").unwrap();

        let settled = file.settle(&editor(), Ok(exited(0)));

        assert_eq!(settled.warning, None);
        assert!(!dir.exists());
    }

    #[test]
    fn a_directory_that_cannot_be_removed_is_reported_with_its_path() {
        let file = DraftFile::create("x").unwrap();
        let dir = file.path().parent().unwrap().to_owned();
        // Nothing inside a directory can be removed from it without write permission.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();

        let settled = file.settle(&editor(), Ok(exited(0)));

        fs::set_permissions(&dir, fs::Permissions::from_mode(PRIVATE_DIR)).unwrap();
        let warning = settled.warning.unwrap();
        assert!(warning.contains(&dir.display().to_string()), "{warning}");
        fs::remove_dir_all(dir).unwrap();
    }
}
