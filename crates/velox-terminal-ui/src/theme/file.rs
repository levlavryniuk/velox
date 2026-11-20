//! Reading `theme.toml`: an optional `extends` naming a bundled theme, and an optional flat
//! `[colors]` table of overrides. Everything wrong with the file is reported, each with the line
//! and column it is at.

use std::fmt;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use toml_edit::{Document, Item, TableLike, Value, value};
use velox_engine::line_and_column;

use super::bundled::{self, Extends};
use super::colour::{Colour, FORMS};
use super::key::Key;

/// What `theme.toml` asks for.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    /// The bundled family or variant `extends` names; `None` when it is not there.
    pub(super) extends: Option<Extends>,
    /// The colours the user sets, in the order they wrote them.
    pub(super) overrides: Vec<(Key, Colour)>,
}

/// Why a theme could not be loaded.
#[derive(Debug)]
pub enum ThemeError {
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

impl fmt::Display for ThemeError {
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

impl std::error::Error for ThemeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Invalid { .. } => None,
        }
    }
}

/// What is wrong at one place in the file.
struct Problem {
    at: Option<Range<usize>>,
    message: String,
}

/// What `source`, the text of the theme file at `path`, asks for, or what is wrong with it.
pub(super) fn read(source: &str, path: &Path) -> Result<Choice, ThemeError> {
    let mut reader = Reader::default();
    match Document::parse(source) {
        Ok(document) => reader.read_file(document.as_table()),
        Err(error) => reader.problem(error.span(), error.message()),
    }
    if reader.problems.is_empty() {
        return Ok(reader.choice);
    }
    Err(invalid(source, path, reader.problems))
}

/// `problems` found in `source`, the text of the file at `path`, each with its line and column.
fn invalid(source: &str, path: &Path, problems: Vec<Problem>) -> ThemeError {
    let problems = problems
        .into_iter()
        .map(|Problem { at, message }| {
            let (line, column) = line_and_column(source, at.map_or(0, |at| at.start));
            format!("{line}:{column}: {message}")
        })
        .collect();
    ThemeError::Invalid {
        path: path.to_owned(),
        problems,
    }
}

/// `source`, the text of the theme file at `path`, with `extends` set to `id` and everything
/// else as it was: comments, spacing, the overrides. A file that has no `extends` gets one.
///
/// # Errors
///
/// Returns what is wrong with `source` when it is not a valid theme file: it is not edited then.
pub(super) fn with_extends(source: &str, path: &Path, id: &str) -> Result<String, ThemeError> {
    read(source, path)?;
    let mut document = Document::parse(source)
        .map_err(|error| {
            let problem = Problem {
                at: error.span(),
                message: error.message().to_owned(),
            };
            invalid(source, path, vec![problem])
        })?
        .into_mut();
    let root = document.as_table_mut();
    match root.get_mut("extends") {
        Some(item) => {
            let mut chosen = Value::from(id);
            if let Some(written) = item.as_value() {
                *chosen.decor_mut() = written.decor().clone();
            }
            *item = Item::Value(chosen);
        }
        None => {
            root.insert("extends", value(id));
        }
    }
    Ok(document.to_string())
}

#[derive(Default)]
struct Reader {
    choice: Choice,
    problems: Vec<Problem>,
}

impl Reader {
    fn problem(&mut self, at: Option<Range<usize>>, message: impl Into<String>) {
        self.problems.push(Problem {
            at,
            message: message.into(),
        });
    }

    fn read_file(&mut self, root: &dyn TableLike) {
        for (name, item) in root.iter() {
            match name {
                "extends" => self.read_extends(item),
                "colors" => self.read_colours(item),
                _ => self.problem(
                    key_span(root, name),
                    format!(
                        "unknown key `{name}`: a theme file has `extends` and a `[colors]` table"
                    ),
                ),
            }
        }
    }

    fn read_extends(&mut self, item: &Item) {
        let Some(name) = item.as_str() else {
            self.problem(item.span(), "`extends` must be the name of a bundled theme");
            return;
        };
        match bundled::find(name) {
            Some(extends) => self.choice.extends = Some(extends),
            None => self.problem(
                item.span(),
                format!(
                    "unknown theme `{name}`: the bundled themes are {}",
                    bundled::names().join(", ")
                ),
            ),
        }
    }

    fn read_colours(&mut self, item: &Item) {
        let Some(table) = item.as_table_like() else {
            self.problem(item.span(), "`colors` must be a table of colours");
            return;
        };
        for (name, item) in table.iter() {
            let Some(key) = Key::named(name) else {
                let known: Vec<&str> = Key::all().map(Key::name).collect();
                self.problem(
                    key_span(table, name),
                    format!(
                        "unknown colour `{name}`: the colours are {}",
                        known.join(", ")
                    ),
                );
                continue;
            };
            match colour_of(item) {
                Ok(colour) => self.choice.overrides.push((key, colour)),
                Err(message) => self.problem(item.span(), format!("`{name}`: {message}")),
            }
        }
    }
}

fn colour_of(item: &Item) -> Result<Colour, String> {
    match item.as_value() {
        Some(Value::String(text)) => Colour::parse(text.value()),
        Some(Value::Integer(index)) => Colour::indexed(*index.value()),
        Some(_) | None => Err(format!("a colour is a string or an integer: use {FORMS}")),
    }
}

fn key_span(table: &dyn TableLike, name: &str) -> Option<Range<usize>> {
    table.get_key_value(name).and_then(|(key, _)| key.span())
}
