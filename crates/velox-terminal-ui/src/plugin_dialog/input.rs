//! An input or a secret: a line of text, which a secret shows as dots.

use crossterm::event::KeyEvent;
use velox_protocol::Answer;

use super::{Form, Outcome, cancel_hint, hint};
use crate::editor::{self, Editor, Keyed};
use crate::keymap::{DialogAction, InputAction, Keymap};
use crate::picker::{GUTTER, View, row_of, title_line};
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;

/// What a secret shows in place of each character typed.
const MASK: char = '•';

pub(super) struct Input {
    title: String,
    placeholder: Option<String>,
    editor: Editor,
    /// Whether what is typed is shown as dots: a secret.
    masked: bool,
}

impl Input {
    pub(super) fn new(title: &str, placeholder: Option<String>) -> Self {
        Self {
            title: title.to_owned(),
            placeholder,
            editor: Editor::default(),
            masked: false,
        }
    }

    pub(super) fn secret(title: &str) -> Self {
        Self {
            masked: true,
            ..Self::new(title, None)
        }
    }

    /// The rows of the editor, with every character shown as a dot and the cursor at the end
    /// when it is a secret.
    fn editor_view(&self, width: usize) -> editor::View {
        if !self.masked {
            return self.editor.view(width);
        }
        let mut dots = Editor::default();
        dots.replace(&MASK.to_string().repeat(self.editor.text().chars().count()));
        dots.view(width)
    }
}

impl Form for Input {
    fn handle(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Outcome {
        match self.editor.on_key(key, width, keymap) {
            Keyed::Edited => Outcome::Open,
            Keyed::Submitted(text) if self.masked => Outcome::Answered(Answer::Secret { text }),
            Keyed::Submitted(text) => Outcome::Answered(Answer::Input { text }),
            Keyed::Cancelled => Outcome::Cancelled,
            Keyed::Scrolled(way) => Outcome::Scrolled(way),
        }
    }

    fn paste(&mut self, text: &str) {
        self.editor.paste(text);
    }

    fn view(&self, width: usize, _height: usize, note: &str, keymap: &Keymap) -> View {
        let rule = Line::styled(&"─".repeat(width), Style::part(Part::Border));
        let mut rows = vec![title_line(&self.title, &[note]), rule.clone()];
        let mut view = self.editor_view(width);
        if let (true, Some(placeholder)) = (self.editor.text().is_empty(), &self.placeholder) {
            view.rows = vec![Line::new(vec![
                Span::new(GUTTER, Style::PLAIN),
                Span::new(placeholder, Style::of(Role::Dim)),
            ])];
        }
        let cursor_row = rows.len() + view.cursor_row;
        rows.extend(view.rows);
        rows.push(rule);
        rows.push(input_hint(width, keymap));
        View {
            rows,
            cursor_row,
            cursor_col: view.cursor_col,
        }
    }
}

/// The keys of a form that asks for text, as the keymap has them.
fn input_hint(width: usize, keymap: &Keymap) -> Line {
    let submit = keymap.label(InputAction::Submit);
    let long = row_of([
        submit.clone().map(|key| format!("{key} submit")),
        cancel_hint(keymap),
    ]);
    let short = row_of([submit, keymap.label(DialogAction::Cancel)]);
    hint(width, &long, &short)
}
