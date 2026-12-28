//! What runs without asking: the plugin's config, and what the user allowed for the session.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ask::{Ask, Grant};
use crate::command;

/// Calls that run without asking. As the plugin's `[plugin.config]`, in every session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Allowed {
    /// Starts of `bash` commands, such as `cargo test`: a command runs without asking when each
    /// command it chains or pipes begins with the words of one of these, and it has no `$`,
    /// backtick, subshell or redirection to a file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
    /// Absolute paths of directories outside the project whose files `read` and `web_read` read
    /// without asking.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    read_directories: Vec<PathBuf>,
    /// Absolute paths of directories outside the project whose files `write` and `edit` change,
    /// and `read` and `web_read` read, without asking.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    write_directories: Vec<PathBuf>,
}

impl Allowed {
    /// Whether `ask` runs without asking.
    pub(crate) fn permits(&self, ask: &Ask) -> bool {
        let holds = |dirs: &[PathBuf], path: &Path| dirs.iter().any(|dir| path.starts_with(dir));
        match ask {
            Ask::Command(command) => command::covers(command, &self.commands),
            Ask::Path { path, writes, .. } => {
                holds(&self.write_directories, path)
                    || (!writes && holds(&self.read_directories, path))
            }
        }
    }

    /// Allows what `other` allows too.
    pub(crate) fn merge(&mut self, other: &Self) {
        self.commands.extend_from_slice(&other.commands);
        self.read_directories
            .extend_from_slice(&other.read_directories);
        self.write_directories
            .extend_from_slice(&other.write_directories);
    }

    /// Allows what `grant` covers too.
    pub(crate) fn add(&mut self, grant: Grant) {
        match grant {
            Grant::Commands(prefixes) => {
                for prefix in prefixes {
                    push_new(&mut self.commands, prefix);
                }
            }
            Grant::Directory { dir, writes: true } => push_new(&mut self.write_directories, dir),
            Grant::Directory { dir, writes: false } => push_new(&mut self.read_directories, dir),
        }
    }
}

fn push_new<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Allowed, Ask, Grant};

    fn file(path: &str, writes: bool) -> Ask {
        Ask::Path {
            tool: if writes { "write" } else { "read" }.to_owned(),
            path: PathBuf::from(path),
            writes,
        }
    }

    fn directory(dir: &str, writes: bool) -> Grant {
        Grant::Directory {
            dir: PathBuf::from(dir),
            writes,
        }
    }

    #[test]
    fn a_grant_permits_what_it_covers_once_added() {
        let mut allowed = Allowed::default();
        let command = Ask::Command("cargo test --all".to_owned());
        let config = file("/etc/ssh/sshd_config", false);
        assert!(!allowed.permits(&command) && !allowed.permits(&config));

        allowed.add(Grant::Commands(vec!["cargo test".to_owned()]));
        allowed.add(Grant::Commands(vec!["cargo test".to_owned()]));
        allowed.add(directory("/etc/ssh", false));

        assert!(allowed.permits(&command) && allowed.permits(&config));
        assert!(!allowed.permits(&Ask::Command("cargo test; rm -rf ~".to_owned())));
        assert!(!allowed.permits(&file("/etc/sshd", false)));
        assert_eq!(allowed.commands.len(), 1, "a grant is remembered once");
    }

    #[test]
    fn reading_a_directory_does_not_allow_writing_it_but_writing_allows_reading() {
        let mut allowed = Allowed::default();
        allowed.add(directory("/skills", false));
        allowed.add(directory("/scratch", true));

        assert!(!allowed.permits(&file("/skills/x/SKILL.md", true)));
        assert!(allowed.permits(&file("/skills/x/SKILL.md", false)));
        assert!(allowed.permits(&file("/scratch/notes.md", true)));
        assert!(allowed.permits(&file("/scratch/notes.md", false)));
    }
}
