//! Which calls ask the user first, and what an approval of one can remember.

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;
use velox_sdk::ToolCall;

use crate::{command, path};

/// A call the user is asked about before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ask {
    /// A `bash` command; every one asks.
    Command(String),
    /// A file outside the project, which `tool` reads or writes.
    Path {
        /// `read`, `write`, `edit` or `web_read`.
        tool: String,
        /// The file, resolved.
        path: PathBuf,
        /// Whether `tool` changes the file.
        writes: bool,
    },
}

impl Ask {
    /// What `call` asks the user, made in `cwd`; `None` when it runs without asking.
    pub(crate) fn of(call: &ToolCall, cwd: &Path) -> Option<Self> {
        let arg = |name| call.args.get(name).and_then(Value::as_str);
        let file = |path, writes| {
            let path = path::resolve(cwd, path);
            let project = path::resolve(cwd, ".");
            (!path.starts_with(project)).then(|| Self::Path {
                tool: call.name.clone(),
                path,
                writes,
            })
        };
        match call.name.as_str() {
            "bash" => Some(Self::Command(arg("command").unwrap_or_default().to_owned())),
            "read" => file(arg("path")?, false),
            "write" | "edit" => file(arg("path")?, true),
            // `web_read` trims its source before it tells a path from a URL.
            "web_read" => arg("source")
                .map(str::trim)
                .filter(|source| !source.starts_with("http://") && !source.starts_with("https://"))
                .and_then(|source| file(source, false)),
            _ => None,
        }
    }

    /// What allowing this for longer than once remembers; `None` when it can only be allowed
    /// once.
    pub(crate) fn grant(&self) -> Option<Grant> {
        match self {
            Self::Command(command) => command::prefixes(command).map(Grant::Commands),
            Self::Path { path, writes, .. } => {
                path.parent()
                    .filter(|dir| !is_too_broad(dir))
                    .map(|dir| Grant::Directory {
                        dir: dir.to_owned(),
                        writes: *writes,
                    })
            }
        }
    }

    /// The question put to the user, with what a terminal would not show written out.
    pub(crate) fn question(&self) -> String {
        let question = match self {
            Self::Command(command) => format!("Run this bash command?\n\n{command}"),
            Self::Path { tool, path, .. } => format!(
                "Let `{tool}` use this file outside the project?\n\n{}",
                path.display()
            ),
        };
        question.chars().map(visible).collect()
    }
}

/// Whether a directory is too broad to allow as a whole: the root, or one that holds the home
/// directory, which holds velox's own config.
fn is_too_broad(dir: &Path) -> bool {
    let home = std::env::home_dir().map(|home| home.canonicalize().unwrap_or(home));
    dir.parent().is_none() || home.is_some_and(|home| home.starts_with(dir))
}

/// `c` as the user should read it: itself, or written out as `\u{…}` when a terminal would hide
/// it or reorder the text around it.
fn visible(c: char) -> String {
    let hidden = (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    if hidden {
        format!("\\u{{{:x}}}", u32::from(c))
    } else {
        c.to_string()
    }
}

/// What the user allows beyond one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Grant {
    /// Commands that start with the words of one of these.
    Commands(Vec<String>),
    /// Files in this directory and below it: reading them, and writing them too when `writes`.
    Directory { dir: PathBuf, writes: bool },
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Commands(prefixes) => write!(f, "`{}` commands", prefixes.join("`, `")),
            Self::Directory { dir, writes } => {
                let access = if *writes {
                    "reading and writing"
                } else {
                    "reading"
                };
                write!(f, "{access} files in {}", dir.display())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::json;
    use velox_sdk::ToolCall;

    use super::{Ask, Grant};

    // Paths here exist nowhere, so they resolve by name: a real one such as /etc is a symlink
    // on macOS.
    const CWD: &str = "/no/such/project";

    fn ask(name: &str, args: serde_json::Value) -> Option<Ask> {
        let call = ToolCall {
            id: "c0".to_owned(),
            name: name.to_owned(),
            args,
        };
        Ask::of(&call, Path::new(CWD))
    }

    fn outside(tool: &str, path: &str, writes: bool) -> Ask {
        Ask::Path {
            tool: tool.to_owned(),
            path: PathBuf::from(path),
            writes,
        }
    }

    #[test]
    fn bash_always_asks_and_files_ask_only_outside_the_project() {
        assert_eq!(
            ask("bash", json!({"command": "ls"})),
            Some(Ask::Command("ls".to_owned()))
        );
        assert_eq!(ask("read", json!({"path": "src/lib.rs"})), None);
        assert_eq!(ask("write", json!({"path": "/no/such/project/x"})), None);
        assert_eq!(
            ask("read", json!({"path": "/nowhere/passwd"})),
            Some(outside("read", "/nowhere/passwd", false))
        );
        assert_eq!(
            ask("edit", json!({"path": "../project-b/x"})),
            Some(outside("edit", "/no/such/project-b/x", true)),
            "a sibling that shares the project's name as a prefix is outside it"
        );
        assert_eq!(
            ask("web_read", json!({"source": "/nowhere/a.pdf"})),
            Some(outside("web_read", "/nowhere/a.pdf", false))
        );
        assert_eq!(ask("web_read", json!({"source": "https://x.org"})), None);
        assert_eq!(ask("web_search", json!({"query": "x"})), None);
    }

    #[test]
    fn web_read_asks_about_the_file_it_opens_once_it_has_trimmed_its_source() {
        assert_eq!(
            ask("web_read", json!({"source": " \t/nowhere/a.pdf\n"})),
            Some(outside("web_read", "/nowhere/a.pdf", false))
        );
    }

    #[test]
    fn an_approval_remembers_a_command_prefix_or_a_directory_and_its_access() {
        let grant = |ask: Option<Ask>| ask.and_then(|ask| ask.grant());
        assert_eq!(
            grant(ask("bash", json!({"command": "cargo test -p x"}))),
            Some(Grant::Commands(vec!["cargo test".to_owned()]))
        );
        assert_eq!(grant(ask("bash", json!({"command": "a > b"}))), None);
        assert_eq!(
            grant(ask("read", json!({"path": "/nowhere/ssh/sshd_config"}))),
            Some(Grant::Directory {
                dir: PathBuf::from("/nowhere/ssh"),
                writes: false
            })
        );
        assert_eq!(
            grant(ask("write", json!({"path": "/nowhere/ssh/sshd_config"}))),
            Some(Grant::Directory {
                dir: PathBuf::from("/nowhere/ssh"),
                writes: true
            })
        );
        assert_eq!(grant(ask("read", json!({"path": "/x"}))), None, "the root");
    }

    #[test]
    fn nothing_in_the_home_directory_itself_is_remembered() {
        let Some(home) = std::env::home_dir() else {
            return;
        };
        let home = home.canonicalize().unwrap_or(home);
        let path = home.join(".bashrc");
        assert_eq!(outside("write", path.to_str().unwrap(), true).grant(), None);
    }

    #[test]
    fn what_a_terminal_hides_is_written_out() {
        let ask = Ask::Command("ls \u{202e}txt.exe\u{1b}[2K".to_owned());
        assert_eq!(
            ask.question(),
            "Run this bash command?\n\nls \\u{202e}txt.exe\\u{1b}[2K"
        );
    }
}
