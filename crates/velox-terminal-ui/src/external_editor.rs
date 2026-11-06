//! Which editor the user's own environment names, and how it is run on the draft.
//!
//! There is no setting for it in velox: `$VISUAL`, else `$EDITOR`, as other terminal programs
//! have it. The value is split into words the way a shell would, without running one, so
//! `code --wait` and a quoted path with spaces work, while pipelines and expansions do not.

use std::fmt;
use std::io;
use std::path::Path;
use std::process::ExitStatus;

use tokio::process::Command;

/// What the environment says about the user's editor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorEnv {
    /// `$VISUAL`, which is preferred.
    pub visual: Option<String>,
    /// `$EDITOR`, which is used when `$VISUAL` says nothing.
    pub editor: Option<String>,
}

impl EditorEnv {
    /// What this process's environment says.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            visual: std::env::var("VISUAL").ok(),
            editor: std::env::var("EDITOR").ok(),
        }
    }

    /// The editor to run: the first of `$VISUAL` and `$EDITOR` that is not blank.
    pub(crate) fn command(&self) -> Result<EditorCommand, CommandError> {
        let (variable, value) = [("$VISUAL", &self.visual), ("$EDITOR", &self.editor)]
            .into_iter()
            .find_map(|(variable, value)| {
                let value = value.as_deref().filter(|value| !value.trim().is_empty())?;
                Some((variable, value))
            })
            .ok_or(CommandError::Unset)?;
        EditorCommand::parse(variable, value)
    }
}

/// An editor and the arguments it is always run with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EditorCommand {
    program: String,
    args: Vec<String>,
}

impl EditorCommand {
    /// The words of `value`, which `variable` holds.
    fn parse(variable: &'static str, value: &str) -> Result<Self, CommandError> {
        let words = shlex::split(value).ok_or(CommandError::Malformed {
            variable,
            reason: "its quotes are not closed",
        })?;
        let mut words = words.into_iter();
        match words.next() {
            Some(program) if !program.is_empty() => Ok(Self {
                program,
                args: words.collect(),
            }),
            Some(_) | None => Err(CommandError::Malformed {
                variable,
                reason: "it names no program",
            }),
        }
    }

    /// The program, as the user wrote it.
    pub(crate) fn program(&self) -> &str {
        &self.program
    }

    /// Runs the editor on `file`, which is one more argument, from `cwd`, with the terminal for
    /// its own, and waits for it to exit.
    pub(crate) async fn run(&self, file: &Path, cwd: &Path) -> io::Result<ExitStatus> {
        Command::new(&self.program)
            .args(&self.args)
            .arg(file)
            .current_dir(cwd)
            .status()
            .await
    }
}

/// Why there is no editor to run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CommandError {
    /// Neither variable names one.
    Unset,
    /// The variable's value is not a command.
    Malformed {
        variable: &'static str,
        reason: &'static str,
    },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unset => f.write_str(
                "Cannot open external editor: neither $VISUAL nor $EDITOR is set. \
                 Set one to your preferred editor, for example EDITOR=nvim.",
            ),
            Self::Malformed { variable, reason } => write!(
                f,
                "Cannot open external editor: {variable} is not a command, {reason}."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(visual: Option<&str>, editor: Option<&str>) -> EditorEnv {
        EditorEnv {
            visual: visual.map(str::to_owned),
            editor: editor.map(str::to_owned),
        }
    }

    fn words(env: &EditorEnv) -> Vec<String> {
        let command = env.command().unwrap();
        std::iter::once(command.program)
            .chain(command.args)
            .collect()
    }

    #[test]
    fn visual_wins_over_editor() {
        assert_eq!(words(&env(Some("nvim -f"), Some("nano"))), ["nvim", "-f"]);
    }

    #[test]
    fn a_blank_value_falls_through() {
        assert_eq!(words(&env(Some("  "), Some("nano"))), ["nano"]);
        assert_eq!(words(&env(Some(""), Some("nano"))), ["nano"]);
        assert_eq!(words(&env(None, Some("nano"))), ["nano"]);
    }

    #[test]
    fn with_neither_there_is_no_editor() {
        assert_eq!(env(None, None).command(), Err(CommandError::Unset));
        assert_eq!(env(Some(" "), Some("")).command(), Err(CommandError::Unset));
    }

    #[test]
    fn quotes_keep_spaces_inside_a_word() {
        let editor = r#""/Applications/Some Editor.app/editor" --wait --name 'a b'"#;

        assert_eq!(
            words(&env(Some(editor), None)),
            [
                "/Applications/Some Editor.app/editor",
                "--wait",
                "--name",
                "a b"
            ],
        );
    }

    #[test]
    fn a_shell_is_not_involved() {
        assert_eq!(
            words(&env(Some("vim $HOME | cat"), None)),
            ["vim", "$HOME", "|", "cat"],
        );
    }

    #[test]
    fn an_unclosed_quote_is_not_a_command() {
        let error = env(Some("vim 'oops"), None).command().unwrap_err();

        assert_eq!(
            error.to_string(),
            "Cannot open external editor: $VISUAL is not a command, its quotes are not closed.",
        );
    }

    #[test]
    fn an_empty_program_is_not_a_command() {
        let error = env(None, Some("''")).command().unwrap_err();

        assert_eq!(
            error.to_string(),
            "Cannot open external editor: $EDITOR is not a command, it names no program.",
        );
    }
}
