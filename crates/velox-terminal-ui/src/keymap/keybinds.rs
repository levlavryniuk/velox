//! Reading `keybinds.toml`: one table per Focus, an action id in it mapping to a key or a list of
//! keys. Everything wrong with the file is reported, each with the line and column it is at.

use std::collections::HashMap;
use std::collections::hash_map;
use std::fmt;
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use toml_edit::{Document, Item, Table, TableLike, Value};
use velox_engine::{ModelRef, line_and_column};
use velox_protocol::ThinkingLevel;

use super::action::{self, Focus, KeyAction};
use super::key::Key;
use super::target::{Parameterized, Target};

/// The keys the user gave each action they mention, which replace the action's defaults.
#[derive(Debug, Default)]
pub(super) struct Overrides {
    keys: HashMap<KeyAction, Vec<Key>>,
    /// The targets the user bound keys to, in the order they wrote them.
    targets: Vec<(Target, Vec<Key>)>,
}

impl Overrides {
    pub(super) fn of(&self, action: KeyAction) -> Option<&[Key]> {
        self.keys.get(&action).map(Vec::as_slice)
    }

    /// The targets the user bound keys to, each with its keys. They are all in `[app]`.
    pub(super) fn targets(&self) -> impl Iterator<Item = (&Target, &[Key])> {
        self.targets
            .iter()
            .map(|(target, keys)| (target, keys.as_slice()))
    }

    /// Whether the user gave `key` to an action of `focus`, which takes it from any default.
    pub(super) fn claims(&self, focus: Focus, key: Key) -> bool {
        let by_action = self
            .keys
            .iter()
            .any(|(action, keys)| action.focus() == focus && keys.contains(&key));
        let by_target = focus == Focus::App && self.targets().any(|(_, keys)| keys.contains(&key));
        by_action || by_target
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
            let at = key_span(table, id);
            if let Some(kind) = Parameterized::ALL
                .into_iter()
                .find(|kind| focus == Focus::App && kind.id() == id)
            {
                self.read_targets(kind, item);
                continue;
            }
            let Some(entry) = action::catalog().find(|e| e.action.focus() == focus && e.id == id)
            else {
                self.problem(at, unknown_action(focus, id));
                continue;
            };
            let keys = self.read_keys(focus, entry.id, item);
            self.overrides.keys.insert(entry.action, keys);
        }
    }

    /// The bindings of a parameterized action: an array of tables, each a target and its keys.
    fn read_targets(&mut self, kind: Parameterized, item: &Item) {
        let tables: Vec<(Option<Range<usize>>, &dyn TableLike)> = match item {
            Item::ArrayOfTables(tables) => tables
                .iter()
                .map(|table| (table.span(), table as &dyn TableLike))
                .collect(),
            Item::Value(Value::Array(values)) => {
                let mut tables = Vec::new();
                for value in values {
                    match value.as_inline_table() {
                        Some(table) => tables.push((value.span(), table as &dyn TableLike)),
                        None => self.problem(value.span(), expected_tables(kind)),
                    }
                }
                tables
            }
            Item::None | Item::Value(_) | Item::Table(_) => {
                self.problem(item.span(), expected_tables(kind));
                return;
            }
        };
        for (at, table) in tables {
            if let Some(binding) = self.read_binding(kind, at, table) {
                self.overrides.targets.push(binding);
            }
        }
    }

    /// One table of a parameterized action: its target and its keys. Every problem in it is
    /// reported, and none of it is kept when there is one.
    fn read_binding(
        &mut self,
        kind: Parameterized,
        at: Option<Range<usize>>,
        table: &dyn TableLike,
    ) -> Option<(Target, Vec<Key>)> {
        let problems_before = self.problems.len();
        for (name, _) in table.iter() {
            if name != "keys" && !kind.fields().contains(&name) {
                self.problem(key_span(table, name), unknown_field(kind, name));
            }
        }
        let fields = Fields { table, at };
        let target = self.read_target(kind, &fields);
        let keys = if let Some(item) = table.get("keys") {
            self.read_keys(Focus::App, kind.id(), item)
        } else {
            self.problem(fields.at, format!("`{}` needs `keys`", kind.id()));
            Vec::new()
        };
        let target = target?;
        (self.problems.len() == problems_before).then_some((target, keys))
    }

    fn read_target(&mut self, kind: Parameterized, field: &Fields<'_>) -> Option<Target> {
        match kind {
            Parameterized::RunCommand => {
                let name = self.required(field, "command")?;
                let args = self.optional(field, "args").unwrap_or_default();
                Some(Target::Command {
                    name: self.command_name(field, name)?,
                    args: args.to_owned(),
                })
            }
            Parameterized::SelectModel => {
                let model = self.required(field, "model");
                let model =
                    model.and_then(|written| self.parsed::<ModelRef>(field, "model", written));
                let level = self.optional(field, "level");
                let level =
                    level.and_then(|written| self.parsed::<ThinkingLevel>(field, "level", written));
                Some(Target::Model {
                    model: model?,
                    level,
                })
            }
            Parameterized::SetThinking => {
                let level = self.required(field, "level")?;
                self.parsed(field, "level", level).map(Target::Thinking)
            }
        }
    }

    /// `written` as the name of a Command, which is written without its slash.
    fn command_name(&mut self, field: &Fields<'_>, written: &str) -> Option<String> {
        let message = if written.is_empty() || written.contains(char::is_whitespace) {
            "a Command name is a single word, `todo`"
        } else if written.starts_with('/') {
            "write the name of the Command without its slash"
        } else {
            return Some(written.to_owned());
        };
        self.problem(field.span_of("command"), format!("`{written}`: {message}"));
        None
    }

    /// The string field `name`, which the table has to have.
    fn required<'t>(&mut self, field: &Fields<'t>, name: &str) -> Option<&'t str> {
        let value = self.optional(field, name);
        if value.is_none() && field.table.get(name).is_none() {
            self.problem(field.at.clone(), format!("missing `{name}`"));
        }
        value
    }

    /// The string field `name`, which the table may have; a field that is not a string is a
    /// problem.
    fn optional<'t>(&mut self, field: &Fields<'t>, name: &str) -> Option<&'t str> {
        let item = field.table.get(name)?;
        let written = item.as_str();
        if written.is_none() {
            self.problem(item.span(), format!("`{name}` must be a string"));
        }
        written
    }

    /// `written`, the value of the field `name`, read as a `T`.
    fn parsed<T: std::str::FromStr<Err = String>>(
        &mut self,
        field: &Fields<'_>,
        name: &str,
        written: &str,
    ) -> Option<T> {
        match written.parse() {
            Ok(value) => Some(value),
            Err(message) => {
                self.problem(field.span_of(name), message);
                None
            }
        }
    }

    /// The keys `item` gives the action `id`, a single key or a list of them. An empty list gives
    /// none, which turns the action's default keys off.
    fn read_keys(&mut self, focus: Focus, id: &'static str, item: &Item) -> Vec<Key> {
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
            .filter_map(|value| self.read_key(focus, id, value))
            .collect()
    }

    fn read_key(&mut self, focus: Focus, id: &'static str, value: &Value) -> Option<Key> {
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
        if key.types_text() && focus != Focus::Confirm {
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
                free.insert(id);
                Some(key)
            }
        }
    }

    fn problem(&mut self, at: Option<Range<usize>>, message: impl Into<String>) {
        self.problems.push(Problem::at(at, message));
    }
}

/// The fields of one table of a parameterized action, and where the table is.
struct Fields<'t> {
    table: &'t dyn TableLike,
    at: Option<Range<usize>>,
}

impl Fields<'_> {
    /// Where the field `name` is written, else where the table is.
    fn span_of(&self, name: &str) -> Option<Range<usize>> {
        self.table
            .get(name)
            .and_then(Item::span)
            .or_else(|| self.at.clone())
    }
}

fn key_span(table: &dyn TableLike, name: &str) -> Option<Range<usize>> {
    table.get_key_value(name).and_then(|(key, _)| key.span())
}

fn expected_tables(kind: Parameterized) -> String {
    let id = kind.id();
    format!("`{id}` must be an array of tables: `[[app.{id}]]`")
}

fn unknown_field(kind: Parameterized, name: &str) -> String {
    let known = kind.fields().iter().chain(&["keys"]);
    let known: Vec<&str> = known.copied().collect();
    format!(
        "unknown field `{name}` of `{}`: the fields are {}",
        kind.id(),
        known.join(", ")
    )
}

fn unknown_action(focus: Focus, id: &str) -> String {
    let parameterized = Parameterized::ALL
        .into_iter()
        .filter(|_| focus == Focus::App)
        .map(Parameterized::id);
    let known: Vec<&str> = action::catalog()
        .filter(|entry| entry.action.focus() == focus)
        .map(|entry| entry.id)
        .chain(parameterized)
        .collect();
    format!(
        "unknown action `{id}` in [{focus}]: the actions are {}",
        known.join(", ")
    )
}
