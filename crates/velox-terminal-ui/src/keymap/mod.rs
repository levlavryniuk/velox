//! The keymap: which key does what, in which Focus.
//!
//! One built-in table of defaults, and the user's `keybinds.toml` on top of it. The keymap
//! belongs to the Front-end alone; the Core and plugins know nothing about keys.
//!
//! Keys are looked up through a chain of Focuses, innermost first. A matched action that has
//! nothing to do declines, and the lookup goes on outward; one that acts consumes the key.

mod action;
mod key;
mod keybinds;

use std::collections::HashMap;
use std::io;
use std::path::Path;

pub(crate) use action::{AppAction, CompletionAction, DraftAction, Focus, InputAction, KeyAction};
pub(crate) use key::Key;
pub use keybinds::KeymapError;

use keybinds::Overrides;

/// What a key action did when it was given a key.
pub(crate) enum Reaction<T> {
    /// It had nothing to do, so the key is for the next Focus out.
    Declines,
    /// It acted, which consumes the key.
    Acts(T),
}

/// The Focuses a key goes through on the main draft, innermost first: the candidates, while
/// there are some, then the draft, the text and the app.
pub(crate) const fn main_draft(completing: bool) -> &'static [Focus] {
    if completing {
        &[Focus::Completion, Focus::Draft, Focus::Input, Focus::App]
    } else {
        &[Focus::Draft, Focus::Input, Focus::App]
    }
}

/// Every keybinding in effect: the defaults and the user's changes to them.
#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: HashMap<(Focus, Key), KeyAction>,
}

impl Default for Keymap {
    /// The keymap with no changes: what velox does when there is no `keybinds.toml`.
    fn default() -> Self {
        Self::with(&Overrides::default())
    }
}

impl Keymap {
    /// The keymap `path` describes. A missing file is not an error: it means the defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KeymapError`] when the file cannot be read, is malformed, or names a Focus,
    /// action or key that does not exist; the message carries the file, line and column of
    /// every problem.
    pub fn load(path: &Path) -> Result<Self, KeymapError> {
        match std::fs::read_to_string(path) {
            Ok(source) => Self::parse(&source, path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(KeymapError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// The keymap that the `source` of a `keybinds.toml` describes; `path` names it in errors.
    ///
    /// # Errors
    ///
    /// Returns [`KeymapError`] as [`Keymap::load`] does, for everything but reading.
    pub fn parse(source: &str, path: &Path) -> Result<Self, KeymapError> {
        keybinds::read(source, path.to_owned()).map(|overrides| Self::with(&overrides))
    }

    /// The defaults with `overrides` on top. What the user wrote for an action replaces its
    /// defaults, and a key the user claims is taken from the default action that had it.
    fn with(overrides: &Overrides) -> Self {
        let mut bindings = HashMap::new();
        for entry in action::catalog() {
            let focus = entry.action.focus();
            let keys = match overrides.of(entry.action) {
                Some(keys) => keys.to_vec(),
                None => entry
                    .defaults
                    .iter()
                    .map(|written| default_key(written))
                    .filter(|key| !overrides.claims(focus, *key))
                    .collect(),
            };
            for key in keys {
                bindings.insert((focus, key), entry.action);
            }
        }
        Self { bindings }
    }

    /// Looks `key` up in `chain`, innermost Focus first, and has `perform` carry out each action
    /// found until one acts. `None` when none did: the key is then free to be typed.
    pub(crate) fn route<T>(
        &self,
        chain: &[Focus],
        key: Key,
        mut perform: impl FnMut(KeyAction) -> Reaction<T>,
    ) -> Option<T> {
        chain
            .iter()
            .filter_map(|focus| self.bindings.get(&(*focus, key)))
            .find_map(|action| match perform(*action) {
                Reaction::Acts(done) => Some(done),
                Reaction::Declines => None,
            })
    }
}

fn default_key(written: &str) -> Key {
    // The built-in table is part of the program, and every test builds the default keymap.
    #[expect(
        clippy::expect_used,
        reason = "a built-in default that does not parse is a bug"
    )]
    let key = written.parse().expect("a built-in key that parses");
    key
}

#[cfg(test)]
mod tests;
