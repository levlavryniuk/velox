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
mod target;

use std::collections::HashMap;
use std::io;
use std::path::Path;

pub(crate) use action::{
    Actions, AppAction, CompletionAction, ConfirmAction, DialogAction, DraftAction, Focus,
    InputAction, KeyAction, Kind, ModelPickerAction, PickerAction, QuestionnaireAction,
};
pub(crate) use key::Key;
pub use keybinds::KeymapError;
pub(crate) use target::{Binding, Parameterized, Target, TargetId};

use keybinds::Overrides;

use crate::scroll::Way;

/// What a key action did when it was given a key.
pub(crate) enum Reaction<T> {
    /// It had nothing to do, so the key is for the next Focus out.
    Declines,
    /// It acted, which consumes the key.
    Acts(T),
}

impl<T> Reaction<T> {
    /// The same reaction, with what the action did made into something else.
    pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> Reaction<U> {
        match self {
            Self::Declines => Reaction::Declines,
            Self::Acts(done) => Reaction::Acts(f(done)),
        }
    }
}

/// The Focuses a key goes through on the main draft, innermost first: the candidates, while
/// there are some, then the draft, the text, the app and the conversation.
pub(crate) const fn main_draft(completing: bool) -> &'static [Focus] {
    if completing {
        &[
            Focus::Completion,
            Focus::Draft,
            Focus::Input,
            Focus::App,
            Focus::Conversation,
        ]
    } else {
        &[Focus::Draft, Focus::Input, Focus::App, Focus::Conversation]
    }
}

/// The Focuses a key goes through in a question whose own Focus is `own`, innermost first: that
/// one, the dialog's, and the conversation's behind it.
pub(crate) const fn question(own: Focus) -> [Focus; 3] {
    [own, Focus::Dialog, Focus::Conversation]
}

/// The Focuses a key goes through in a list that has actions of its own, as the model picker
/// does, innermost first: that one, the list's, the dialog's and the conversation's.
pub(crate) const fn specialised_picker(own: Focus) -> [Focus; 4] {
    [own, Focus::Picker, Focus::Dialog, Focus::Conversation]
}

/// The Focuses a key goes through while an answer to a questionnaire is being written,
/// innermost first: the text's, then the questionnaire's, the dialog's and the conversation's. A
/// key that types text is typed before any of them sees it.
pub(crate) const WRITING_AN_ANSWER: [Focus; 4] = [
    Focus::Input,
    Focus::Questionnaire,
    Focus::Dialog,
    Focus::Conversation,
];

/// The Focuses a key goes through while a note on a questionnaire is written, innermost first:
/// the text's, then the dialog's and the conversation's. A key that types text is typed before
/// any of them sees it, and the dialog's cancel closes the note rather than declining.
pub(crate) const WRITING_A_NOTE: [Focus; 3] = [Focus::Input, Focus::Dialog, Focus::Conversation];

/// The Focus a key goes through where nothing is open to take it, as in a prompter that waits on
/// something that has no question.
pub(crate) const WAITING: &[Focus] = &[Focus::Dialog];

/// What a key did in a question.
pub(crate) enum Asked<T> {
    /// One of the question's own actions acted.
    Acted(T),
    /// The key gives the question up.
    Cancelled,
    /// The key scrolls the conversation behind the question, this way.
    Scrolled(Way),
}

impl<T> Asked<T> {
    /// What `action` does when it is of a Focus that every question shares: it gives the question
    /// up, or scrolls the conversation behind it. `None` for an action of any other Focus.
    pub(crate) fn shared(action: KeyAction) -> Option<Self> {
        match action {
            KeyAction::Dialog(DialogAction::Cancel) => Some(Self::Cancelled),
            KeyAction::Conversation(action) => Some(Self::Scrolled(action.way())),
            KeyAction::App(_)
            | KeyAction::Draft(_)
            | KeyAction::Completion(_)
            | KeyAction::Input(_)
            | KeyAction::ModelPicker(_)
            | KeyAction::Picker(_)
            | KeyAction::Confirm(_)
            | KeyAction::Questionnaire(_) => None,
        }
    }
}

/// How an action's keys compare with the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// The keys it has out of the box, which may be none.
    Default,
    /// Other keys than the defaults, or fewer of them.
    Custom,
    /// No key left, where it had some out of the box.
    Disabled,
}

/// One action as the user's `/keymap` lists it.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    pub(crate) id: &'static str,
    pub(crate) description: &'static str,
    pub(crate) keys: Vec<Key>,
    pub(crate) standing: Standing,
}

/// What one action has out of the box: a row of the default table the docs print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultBinding {
    /// The Focus's table in `keybinds.toml`.
    pub focus: &'static str,
    /// The action's id.
    pub action: &'static str,
    /// The keys it has until the user changes them, as they are written; none for an action that
    /// has no key out of the box.
    pub keys: Vec<&'static str>,
    /// What it does, in one line.
    pub description: &'static str,
}

/// The built-in keymap, Focus by Focus in the order routing walks them and then the questions',
/// and action by action within each.
#[must_use]
pub fn default_bindings() -> Vec<DefaultBinding> {
    Focus::ALL
        .into_iter()
        .flat_map(|focus| {
            action::catalog()
                .filter(move |entry| entry.action.focus() == focus)
                .map(move |entry| DefaultBinding {
                    focus: focus.name(),
                    action: entry.id,
                    keys: entry.defaults.to_vec(),
                    description: entry.description,
                })
        })
        .collect()
}

/// Every keybinding in effect: the defaults and the user's changes to them.
#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: HashMap<(Focus, Key), KeyAction>,
    /// The keys each action has, in the order they were given.
    keys: HashMap<KeyAction, Vec<Key>>,
    /// The keys the user bound by naming a target, with what each aims at.
    bound: Vec<Binding>,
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
    /// defaults, and a key the user claims is taken from the default action that had it, by an
    /// action of the catalog or by a target.
    fn with(overrides: &Overrides) -> Self {
        let mut bindings = HashMap::new();
        let mut effective = HashMap::new();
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
            for key in &keys {
                bindings.insert((focus, *key), entry.action);
            }
            effective.insert(entry.action, keys);
        }
        for (at, bound) in overrides.bindings().iter().enumerate() {
            for key in &bound.keys {
                bindings.insert((Focus::App, *key), AppAction::Bound(TargetId(at)).into());
            }
        }
        Self {
            bindings,
            keys: effective,
            bound: overrides.bindings().to_vec(),
        }
    }

    /// What a key the user bound by naming a target aims at. `None` for a target of another
    /// keymap, which no key of this one is bound to.
    pub(crate) fn target(&self, id: TargetId) -> Option<&Target> {
        self.bound.get(id.0).map(|bound| &bound.target)
    }

    /// The actions of `focus` as they stand, each with the keys it has now, in catalog order.
    pub(crate) fn listing(&self, focus: Focus) -> Vec<Listed> {
        action::catalog()
            .filter(|entry| entry.action.focus() == focus)
            .map(|entry| {
                let keys = self.keys.get(&entry.action).cloned().unwrap_or_default();
                let defaults: Vec<Key> = entry.defaults.iter().map(|d| default_key(d)).collect();
                let standing = if keys == defaults {
                    Standing::Default
                } else if keys.is_empty() {
                    Standing::Disabled
                } else {
                    Standing::Custom
                };
                Listed {
                    id: entry.id,
                    description: entry.description,
                    keys,
                    standing,
                }
            })
            .collect()
    }

    /// The keys the user bound by naming a target, in the order they wrote them.
    pub(crate) fn bound(&self) -> &[Binding] {
        &self.bound
    }

    /// The first key `action` has, as a person reads it (`Ctrl+C`). `None` when it has none, as
    /// when the user turned it off.
    pub(crate) fn label(&self, action: impl Into<KeyAction>) -> Option<String> {
        self.first_key(action.into()).map(Key::label)
    }

    /// The first keys of two actions that are read together, `↑↓`, `y/n` or `Ctrl+K/Ctrl+J`; just
    /// the one when only one of them has a key, and `None` when neither has.
    pub(crate) fn label_pair(
        &self,
        first: impl Into<KeyAction>,
        second: impl Into<KeyAction>,
    ) -> Option<String> {
        let labels: Vec<String> = [first.into(), second.into()]
            .into_iter()
            .filter_map(|action| self.first_key(action))
            .map(Key::label)
            .collect();
        match labels.as_slice() {
            [] => None,
            [first, second] if is_arrow(first) && is_arrow(second) => Some(labels.concat()),
            _ => Some(labels.join("/")),
        }
    }

    fn first_key(&self, action: KeyAction) -> Option<Key> {
        self.keys.get(&action)?.first().copied()
    }

    /// Looks `key` up as a question of kind `A` has it, which is its own Focus and then the
    /// ones every question shares, and has `own` carry out each action of the question's found
    /// until one acts. `None` when none did: the key is then free to be typed.
    pub(crate) fn route_question<A: Actions, T>(
        &self,
        key: Key,
        mut own: impl FnMut(A) -> Reaction<T>,
    ) -> Option<Asked<T>> {
        self.route(&question(A::FOCUS), key, |action| {
            if let Some(action) = A::found_in(action) {
                own(action).map(Asked::Acted)
            } else {
                // The chain holds no other Focus than the shared ones.
                Asked::shared(action).map_or(Reaction::Declines, Reaction::Acts)
            }
        })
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

fn is_arrow(label: &str) -> bool {
    matches!(label, "↑" | "↓" | "←" | "→")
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
