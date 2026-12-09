//! Completing what is typed after a slash: command names, filtered fuzzily as the user types, and
//! the arguments of a plugin command, which the plugin offers. A slash further on in a message
//! completes the name of a skill to attach. And what is typed after an `@`: a path, which the
//! file system offers.

use velox_engine::{CommandInfo, CommandKind, split_command};
use velox_protocol::Completion;

use crate::fuzzy;
use crate::paths::{PathSearch, Roots};
use crate::style::{Line, Role, Span, Style};

/// The most candidates shown at once.
const MAX_ROWS: usize = 6;
const GUTTER: &str = " ";

/// What the TUI wants completions for, which takes time to find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// The arguments of a plugin command.
    Arguments {
        /// The command, without the slash.
        command: String,
        /// What has been typed after its name.
        prefix: String,
    },
    /// A path after an `@`.
    Path {
        /// The editor text before the `@`.
        before: String,
        /// Where to look, and for what.
        search: PathSearch,
    },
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
    /// Whether the candidates are names for the command the draft starts with.
    names: bool,
}

impl Completions {
    /// The commands that match what has been typed, while the text ends in a name: a slash and
    /// characters with no space yet. Any command may start the text; further on only a skill
    /// has a place, which a message attaches from anywhere, and not in a command's arguments.
    /// `None` when there are none, or the text does not end in a name.
    pub(crate) fn names(commands: &[CommandInfo], text: &str) -> Option<Self> {
        let word = text.rsplit(char::is_whitespace).next()?;
        let before = text.strip_suffix(word)?;
        let query = word.strip_prefix('/')?;
        let leads = before.is_empty();
        let in_arguments = split_command(before).is_some_and(|(name, _)| {
            commands
                .iter()
                .any(|command| command.name == name && command.kind != CommandKind::Skill)
        });
        if in_arguments {
            return None;
        }
        let offered: Vec<_> = commands
            .iter()
            .filter(|command| leads || command.kind == CommandKind::Skill)
            .collect();
        let candidates: Vec<_> = fuzzy::rank(&offered, query, |command| &command.name)
            .into_iter()
            .filter_map(|index| offered.get(index))
            .map(|command| Candidate {
                replacement: format!("{before}/{} ", command.name),
                label: format!("/{}", command.name),
                note: command.description.clone(),
            })
            .collect();
        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            names: leads,
        })
    }

    /// What to look for, when the text ends in an `@` token: an `@` at the start or after
    /// whitespace, then a path, which runs to the next whitespace unless it opens with a quote.
    pub(crate) fn wanted_path(roots: &Roots, text: &str) -> Option<Wanted> {
        let (before, token) = text
            .rmatch_indices('@')
            .map(|(at, _)| text.split_at(at))
            .find(|(before, _)| before.chars().next_back().is_none_or(char::is_whitespace))?;
        let typed = token.strip_prefix('@')?;
        let typed = match typed.strip_prefix('"') {
            Some(quoted) if quoted.contains('"') => return None,
            Some(quoted) => quoted,
            None if typed.contains(char::is_whitespace) => return None,
            None => typed,
        };
        Some(Wanted::Path {
            before: before.to_owned(),
            search: PathSearch::new(roots, typed),
        })
    }

    /// What to ask a plugin for, when `text` is the name of a command that completes its
    /// arguments, a space and some arguments.
    pub(crate) fn wanted(commands: &[CommandInfo], text: &str) -> Option<Wanted> {
        let (name, prefix) = text.strip_prefix('/')?.split_once(char::is_whitespace)?;
        let command = commands
            .iter()
            .find(|command| command.name == name && command.completes)?;
        Some(Wanted::Arguments {
            command: command.name.clone(),
            prefix: prefix.trim_start().to_owned(),
        })
    }

    /// The `answers` to `wanted`. `None` when there are none.
    pub(crate) fn answered(wanted: &Wanted, answers: Vec<Completion>) -> Option<Self> {
        let candidates: Vec<_> = answers
            .into_iter()
            .map(|answer| match wanted {
                Wanted::Arguments { command, .. } => Candidate {
                    replacement: format!("/{command} {}", answer.value),
                    label: answer.value,
                    note: answer.description.unwrap_or_default(),
                },
                Wanted::Path { before, .. } => path_candidate(before, &answer.value),
            })
            .collect();
        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            names: false,
        })
    }

    /// Whether these are names for the command the draft starts with, as opposed to its
    /// arguments, a path, or a skill named further on.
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

/// The candidate that puts `path` after `before` and an `@`. A path with whitespace in it is
/// quoted, the quote left open for a directory so that its entries can be completed next.
fn path_candidate(before: &str, path: &str) -> Candidate {
    let quoted = if path.contains(char::is_whitespace) {
        let close = if path.ends_with('/') { "" } else { "\"" };
        format!("\"{path}{close}")
    } else {
        path.to_owned()
    };
    Candidate {
        replacement: format!("{before}@{quoted}"),
        label: format!("@{path}"),
        note: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use velox_engine::CommandKind;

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

    fn wanted_path(text: &str) -> Option<Wanted> {
        Completions::wanted_path(&Roots::new(Path::new("/w"), None), text)
    }

    fn path_wanted_for(before: &str, typed: &str) -> Wanted {
        Wanted::Path {
            before: before.to_owned(),
            search: PathSearch::new(&Roots::new(Path::new("/w"), None), typed),
        }
    }

    #[test]
    fn an_at_starting_a_word_wants_the_path_after_it() {
        assert_eq!(wanted_path("@src"), Some(path_wanted_for("", "src")));
        assert_eq!(
            wanted_path("read @src/ma"),
            Some(path_wanted_for("read ", "src/ma"))
        );
        assert_eq!(wanted_path("@"), Some(path_wanted_for("", "")));
    }

    #[test]
    fn an_at_inside_a_word_or_followed_by_a_finished_word_wants_nothing() {
        assert_eq!(wanted_path("me@example.com"), None);
        assert_eq!(wanted_path("@src and more"), None);
        assert_eq!(wanted_path("no at sign"), None);
    }

    #[test]
    fn an_open_quote_holds_a_path_with_spaces() {
        assert_eq!(
            wanted_path("@\"My Docs/re"),
            Some(path_wanted_for("", "My Docs/re"))
        );
        assert_eq!(wanted_path("@\"My Docs/report.md\" "), None);
    }

    #[test]
    fn a_path_answer_goes_after_the_text_before_its_at() {
        let wanted = path_wanted_for("read ", "sr");

        let completions = Completions::answered(
            &wanted,
            vec![Completion::new("src/"), Completion::new("sr.rs")],
        )
        .unwrap();

        assert_eq!(replacements(&completions), ["read @src/", "read @sr.rs"]);
        assert!(!completions.is_names());
    }

    #[test]
    fn a_path_with_whitespace_is_quoted_and_a_directorys_quote_stays_open() {
        let wanted = path_wanted_for("", "My");

        let completions = Completions::answered(
            &wanted,
            vec![Completion::new("My Docs/"), Completion::new("My notes.md")],
        )
        .unwrap();

        assert_eq!(
            replacements(&completions),
            ["@\"My Docs/", "@\"My notes.md\""]
        );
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
    fn a_slash_further_on_offers_only_skills_and_keeps_the_text_before_it() {
        let mut commands = commands();
        commands.push(CommandInfo {
            kind: CommandKind::Skill,
            ..command("review", false)
        });

        let completions = Completions::names(&commands, "fix the parser /r").unwrap();

        assert_eq!(replacements(&completions), ["fix the parser /review "]);
        assert!(!completions.is_names(), "enter sends the message");
        for before in ["/review src ", "/usr/bin has\tit "] {
            let completions = Completions::names(&commands, &format!("{before}/")).unwrap();
            assert_eq!(replacements(&completions), [format!("{before}/review ")]);
        }
        assert!(
            Completions::names(&commands, "/todo add /r").is_none(),
            "a command's arguments are its own"
        );
        assert!(Completions::names(&commands, "see /usr/bin").is_none());
    }

    #[test]
    fn arguments_are_wanted_only_for_a_command_that_completes() {
        let wanted = Completions::wanted(&commands(), "/todo  add mi").unwrap();

        assert_eq!(
            wanted,
            Wanted::Arguments {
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
        let wanted = Wanted::Arguments {
            command: "todo".to_owned(),
            prefix: "a".to_owned(),
        };

        let completions = Completions::answered(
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
