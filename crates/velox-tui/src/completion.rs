//! Completing what is typed after a slash: command names, filtered fuzzily as the user types, and
//! the arguments of a plugin command, which the plugin offers.

use std::path::Path;

use velox_core::CommandInfo;
use velox_protocol::Completion;

use crate::fuzzy;
use crate::style::{Line, Role, Span, Style};

/// The most candidates shown at once.
const MAX_ROWS: usize = 6;
const GUTTER: &str = " ";

/// The arguments of a plugin command that the TUI wants completions for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// The command, without the slash.
    pub(crate) command: String,
    /// What has been typed after its name.
    pub(crate) prefix: String,
}

/// One candidate: what the editor holds if it is taken, and how it is listed.
struct Candidate {
    replacement: String,
    label: String,
    note: String,
}

/// A list of candidates with one selected.
pub(crate) struct Completions {
    candidates: Vec<Candidate>,
    selected: usize,
    /// Whether the candidates are command names.
    names: bool,
}

impl Completions {
    /// The commands that match what has been typed, while it is still a name: a slash and
    /// characters with no space yet. `None` when there are none, or the text is not a name.
    pub(crate) fn names(commands: &[CommandInfo], text: &str) -> Option<Self> {
        let query = text.strip_prefix('/')?;
        if query.contains(char::is_whitespace) {
            return None;
        }
        let candidates: Vec<_> = fuzzy::rank(commands, query, |command| &command.name)
            .into_iter()
            .filter_map(|index| commands.get(index))
            .map(|command| Candidate {
                replacement: format!("/{} ", command.name),
                label: format!("/{}", command.name),
                note: command.description.clone(),
            })
            .collect();
        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            names: true,
        })
    }

    /// Fuzzy path candidates after an `@` in the text being edited. They only replace editor
    /// text: choosing one never reads or attaches the path.
    pub(crate) fn paths(cwd: &Path, text: &str) -> Option<Self> {
        let at = text.rfind('@')?;
        let query = text.get(at + 1..)?;
        let before = text.get(..at)?;
        if query.contains(char::is_whitespace) {
            return None;
        }
        let paths = collect_paths(cwd);
        let candidates = fuzzy::rank(&paths, query, |path| path)
            .into_iter()
            .filter_map(|index| paths.get(index))
            .take(MAX_ROWS)
            .map(|path| Candidate {
                replacement: format!("{before}@{path}"),
                label: format!("@{path}"),
                note: String::new(),
            })
            .collect::<Vec<_>>();
        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            names: false,
        })
    }

    /// What to ask a plugin for, when `text` is the name of a command that completes its
    /// arguments, a space and some arguments.
    pub(crate) fn wanted(commands: &[CommandInfo], text: &str) -> Option<Wanted> {
        let (name, prefix) = text.strip_prefix('/')?.split_once(char::is_whitespace)?;
        let command = commands
            .iter()
            .find(|command| command.name == name && command.completes)?;
        Some(Wanted {
            command: command.name.clone(),
            prefix: prefix.trim_start().to_owned(),
        })
    }

    /// The plugin's `answers` to `wanted`. `None` when it offered nothing.
    pub(crate) fn arguments(wanted: &Wanted, answers: Vec<Completion>) -> Option<Self> {
        let candidates: Vec<_> = answers
            .into_iter()
            .map(|answer| Candidate {
                replacement: format!("/{} {}", wanted.command, answer.value),
                label: answer.value,
                note: answer.description.unwrap_or_default(),
            })
            .collect();
        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            names: false,
        })
    }

    /// Whether these are command names, as opposed to arguments.
    pub(crate) fn is_names(&self) -> bool {
        self.names
    }

    pub(crate) fn move_by(&mut self, delta: isize) {
        let last = self.candidates.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    /// What the editor holds if the selected candidate is taken.
    pub(crate) fn replacement(&self) -> Option<&str> {
        self.candidates
            .get(self.selected)
            .map(|candidate| candidate.replacement.as_str())
    }

    /// The candidates as rows, the selected one marked.
    pub(crate) fn view(&self, width: usize) -> Vec<Line> {
        let start = (self.selected + 1).saturating_sub(MAX_ROWS);
        let widest = self
            .candidates
            .iter()
            .map(|candidate| candidate.label.chars().count())
            .max()
            .unwrap_or(0);
        self.candidates
            .iter()
            .enumerate()
            .skip(start)
            .take(MAX_ROWS)
            .map(|(index, candidate)| {
                let style = if index == self.selected {
                    Style::of(Role::Accent)
                } else {
                    Style::PLAIN
                };
                let pad = " ".repeat(widest - candidate.label.chars().count() + 2);
                let room = width.saturating_sub(GUTTER.len() + widest + 2);
                let note: String = candidate.note.chars().take(room).collect();
                Line::new(vec![
                    Span::new(GUTTER, Style::PLAIN),
                    Span::new(&candidate.label, style),
                    Span::new(&pad, Style::PLAIN),
                    Span::new(&note, Style::of(Role::Muted)),
                ])
            })
            .collect()
    }
}

fn collect_paths(cwd: &Path) -> Vec<String> {
    let mut paths: Vec<String> = ignore::WalkBuilder::new(cwd)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .parents(true)
        .build()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(cwd).ok()?;
            (!relative.as_os_str().is_empty()).then_some((
                relative.to_string_lossy().replace('\\', "/"),
                entry.file_type()?.is_dir(),
            ))
        })
        .map(|(mut shown, is_directory)| {
            if is_directory {
                shown.push('/');
            }
            shown
        })
        .take(1_000)
        .collect();
    paths.sort_unstable();
    paths
}

#[cfg(test)]
mod tests {
    use velox_core::CommandKind;

    use super::*;

    fn command(name: &str, completes: bool) -> CommandInfo {
        CommandInfo {
            name: name.to_owned(),
            description: format!("does {name}"),
            kind: CommandKind::Plugin,
            completes,
        }
    }

    fn commands() -> Vec<CommandInfo> {
        vec![
            command("model", false),
            command("resume", false),
            command("todo", true),
        ]
    }

    fn replacements(completions: &Completions) -> Vec<&str> {
        completions
            .candidates
            .iter()
            .map(|candidate| candidate.replacement.as_str())
            .collect()
    }

    #[test]
    fn at_completion_omits_hidden_and_gitignored_paths() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".git")).unwrap();
        std::fs::create_dir_all(directory.path().join(".hidden")).unwrap();
        std::fs::create_dir_all(directory.path().join("ignored")).unwrap();
        std::fs::create_dir_all(directory.path().join("Wallpapers")).unwrap();
        std::fs::write(directory.path().join(".gitignore"), "ignored/\n").unwrap();
        std::fs::write(directory.path().join(".hidden/Wallpaper.qml"), "").unwrap();
        std::fs::write(directory.path().join("ignored/Wallpaper.qml"), "").unwrap();
        std::fs::write(directory.path().join("Wallpapers/Aether.png"), "").unwrap();

        let paths = Completions::paths(directory.path(), "@wallpap").unwrap();

        assert_eq!(
            replacements(&paths),
            ["@Wallpapers/", "@Wallpapers/Aether.png"]
        );
    }

    #[test]
    fn an_at_prefix_finds_paths_fuzzily_and_keeps_the_prefix_on_insert() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("src")).unwrap();
        std::fs::write(directory.path().join("src/main.rs"), "").unwrap();

        let paths = Completions::paths(directory.path(), "read @sm").unwrap();

        assert_eq!(replacements(&paths), ["read @src/main.rs"]);
    }

    #[test]
    fn a_slash_alone_offers_every_command() {
        let completions = Completions::names(&commands(), "/").unwrap();

        assert_eq!(
            replacements(&completions),
            ["/model ", "/resume ", "/todo "]
        );
    }

    #[test]
    fn names_are_filtered_fuzzily() {
        let completions = Completions::names(&commands(), "/rsm").unwrap();

        assert_eq!(replacements(&completions), ["/resume "]);
    }

    #[test]
    fn nothing_is_offered_for_text_that_is_not_a_name_or_matches_none() {
        assert!(Completions::names(&commands(), "model").is_none());
        assert!(Completions::names(&commands(), "/model x").is_none());
        assert!(Completions::names(&commands(), "/zzz").is_none());
    }

    #[test]
    fn arguments_are_wanted_only_for_a_command_that_completes() {
        let wanted = Completions::wanted(&commands(), "/todo  add mi").unwrap();

        assert_eq!(
            wanted,
            Wanted {
                command: "todo".to_owned(),
                prefix: "add mi".to_owned()
            }
        );
        assert!(Completions::wanted(&commands(), "/model x").is_none());
        assert!(
            Completions::wanted(&commands(), "/todo").is_none(),
            "still a name"
        );
    }

    #[test]
    fn an_argument_completion_replaces_the_text_after_the_name() {
        let wanted = Wanted {
            command: "todo".to_owned(),
            prefix: "a".to_owned(),
        };

        let completions = Completions::arguments(
            &wanted,
            vec![Completion::new("add"), Completion::new("archive")],
        )
        .unwrap();

        assert_eq!(replacements(&completions), ["/todo add", "/todo archive"]);
        assert!(!completions.is_names());
    }

    #[test]
    fn the_selection_stays_within_the_list() {
        let mut completions = Completions::names(&commands(), "/").unwrap();
        completions.move_by(-1);
        assert_eq!(completions.replacement(), Some("/model "));
        completions.move_by(10);
        assert_eq!(completions.replacement(), Some("/todo "));
    }
}
