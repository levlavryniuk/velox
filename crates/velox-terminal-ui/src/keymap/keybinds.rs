//! Reading `keybinds.toml`: one table per Focus, an action id in it mapping to a key or a list of
//! keys. Everything wrong with the file is reported, each with the line and column it is at.

use std::collections::HashMap;
use std::collections::hash_map;
use std::fmt;
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use toml_edit::{Document, Item, Table, TableLike, Value};
use velox_engine::line_and_column;

use super::action::{self, Focus, KeyAction};
use super::key::Key;

/// The keys the user gave each action they mention, which replace the action's defaults.
#[derive(Debug, Default)]
pub(super) struct Overrides {
    keys: HashMap<KeyAction, Vec<Key>>,
}

impl Overrides {
    pub(super) fn of(&self, action: KeyAction) -> Option<&[Key]> {
        self.keys.get(&action).map(Vec::as_slice)
    }

    /// Whether the user gave `key` to an action of `focus`, which takes it from any default.
    pub(super) fn claims(&self, focus: Focus, key: Key) -> bool {
        self.keys
            .iter()
            .any(|(action, keys)| action.focus() == focus && keys.contains(&key))
    }
}

/// What is wrong at one place in the file.
#[derive(Debug)]
struct Problem {
    at: Option<Range<usize>>,
    message: String,
}

impl Problem {
    fn at(at: Option<Range<usize>>, message: impl Into<String>) -> Self {
        Self {
            at,
            message: message.into(),
        }
    }
}

/// Why a keymap could not be loaded.
#[derive(Debug)]
pub enum KeymapError {
    /// The file exists but could not be read.
    Read {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file is not valid; every problem found in it, one to a line, each with its place.
    Invalid {
        /// The file, for the message.
        path: PathBuf,
        /// The problems, as `line:column: message`.
        problems: Vec<String>,
    },
}

impl fmt::Display for KeymapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(f, "could not read {}: {source}", path.display())
            }
            Self::Invalid { path, problems } => {
                let path = path.display();
                let lines: Vec<String> = problems
                    .iter()
                    .map(|problem| format!("{path}:{problem}"))
                    .collect();
                f.write_str(&lines.join("\n"))
            }
        }
    }
}

impl std::error::Error for KeymapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Invalid { .. } => None,
        }
    }
}

/// The overrides in `source`, or what is wrong with it.
pub(super) fn read(source: &str, path: PathBuf) -> Result<Overrides, KeymapError> {
    let mut reader = Reader::default();
    match Document::parse(source) {
        Ok(document) => reader.read_focuses(document.as_table()),
        Err(error) => reader
            .problems
            .push(Problem::at(error.span(), error.message())),
    }
    if reader.problems.is_empty() {
        return Ok(reader.overrides);
    }
    let problems = reader
        .problems
        .into_iter()
        .map(|Problem { at, message }| {
            let (line, column) = line_and_column(source, at.map_or(0, |at| at.start));
            format!("{line}:{column}: {message}")
        })
        .collect();
    Err(KeymapError::Invalid { path, problems })
}

#[derive(Default)]
struct Reader {
    overrides: Overrides,
    problems: Vec<Problem>,
    /// The action each key was given to, per Focus, to tell a key given twice.
    given: HashMap<(Focus, Key), &'static str>,
}

impl Reader {
    fn read_focuses(&mut self, root: &Table) {
        for (name, item) in root {
            let at = key_span(root, name);
            let Some(focus) = Focus::ALL.into_iter().find(|focus| focus.name() == name) else {
                let known = Focus::ALL.map(Focus::name).join(", ");
                self.problem(
                    at,
                    format!("unknown focus `{name}`: the focuses are {known}"),
                );
                continue;
            };
            match item.as_table_like() {
                Some(table) => self.read_actions(focus, table),
                None => self.problem(at, format!("`{name}` must be a table of actions")),
            }
        }
    }

    fn read_actions(&mut self, focus: Focus, table: &dyn TableLike) {
        for (id, item) in table.iter() {
            let at = table.get_key_value(id).and_then(|(key, _)| key.span());
            let Some(entry) = action::catalog().find(|e| e.action.focus() == focus && e.id == id)
            else {
                self.problem(at, unknown_action(focus, id));
                continue;
            };
            let keys = self.read_keys(focus, entry, item);
            self.overrides.keys.insert(entry.action, keys);
        }
    }

    /// The keys `item` gives `entry`, a single key or a list of them. An empty list gives none,
    /// which turns the action's default keys off.
    fn read_keys(&mut self, focus: Focus, entry: action::Entry, item: &Item) -> Vec<Key> {
        let written: Vec<&Value> = match item.as_value() {
            Some(Value::Array(keys)) => keys.iter().collect(),
            Some(value @ Value::String(_)) => vec![value],
            _ => {
                let message = "expected a key such as \"ctrl+e\", or a list of keys";
                self.problem(item.span(), message);
                return Vec::new();
            }
        };
        written
            .into_iter()
            .filter_map(|value| self.read_key(focus, entry, value))
            .collect()
    }

    fn read_key(&mut self, focus: Focus, entry: action::Entry, value: &Value) -> Option<Key> {
        let Some(written) = value.as_str() else {
            self.problem(value.span(), "expected a key such as \"ctrl+e\"");
            return None;
        };
        let key: Key = match written.parse() {
            Ok(key) => key,
            Err(error) => {
                self.problem(value.span(), format!("`{written}`: {error}"));
                return None;
            }
        };
        if key.types_text() {
            let message = format!(
                "`{written}` types text, so it cannot be bound in [{focus}]: add ctrl or alt"
            );
            self.problem(value.span(), message);
            return None;
        }
        match self.given.entry((focus, key)) {
            hash_map::Entry::Occupied(first) => {
                let message = format!("`{key}` is already bound to `{}` in [{focus}]", first.get());
                self.problem(value.span(), message);
                None
            }
            hash_map::Entry::Vacant(free) => {
                free.insert(entry.id);
                Some(key)
            }
        }
    }

    fn problem(&mut self, at: Option<Range<usize>>, message: impl Into<String>) {
        self.problems.push(Problem::at(at, message));
    }
}

fn key_span(table: &Table, name: &str) -> Option<Range<usize>> {
    table.get_key_value(name).and_then(|(key, _)| key.span())
}

fn unknown_action(focus: Focus, id: &str) -> String {
    let known: Vec<&str> = action::catalog()
        .filter(|entry| entry.action.focus() == focus)
        .map(|entry| entry.id)
        .collect();
    format!(
        "unknown action `{id}` in [{focus}]: the actions are {}",
        known.join(", ")
    )
}
