//! A select: one of the plugin's options, chosen from a list the user can narrow by typing.

use crossterm::event::KeyEvent;
use velox_protocol::Answer;

use super::{Form, Outcome, Rows};
use crate::keymap::Keymap;
use crate::picker::{Entry, Pick, Picker, View};

/// A choice, as the index of the option in the plugin's list.
pub(super) struct Select(Picker<usize>);

impl Select {
    pub(super) fn new(title: &str, options: &[String]) -> Self {
        let entries = options
            .iter()
            .enumerate()
            .map(|(index, option)| Entry {
                label: option.clone(),
                note: String::new(),
                detail: Vec::new(),
                trail: Vec::new(),
                value: index,
            })
            .collect();
        Self(Picker::new(title, entries, 0))
    }
}

impl Form for Select {
    fn handle(&mut self, key: KeyEvent, _width: usize, keymap: &Keymap) -> Outcome {
        match self.0.handle(key, keymap) {
            Pick::Open => Outcome::Open,
            Pick::Cancelled => Outcome::Cancelled,
            Pick::Scrolled(way) => Outcome::Scrolled(way),
            Pick::Chosen(index) => Outcome::Answered(Answer::Select { index }),
        }
    }

    fn paste(&mut self, text: &str) {
        self.0.paste(text);
    }

    fn view(&self, width: usize, rows: Rows, note: &str, keymap: &Keymap) -> View {
        self.0.view_noted(width, rows.spare, note, keymap)
    }
}
