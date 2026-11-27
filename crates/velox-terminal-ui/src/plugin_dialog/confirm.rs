//! A confirm: yes or no, with the cursor on one of the two.

use crossterm::event::KeyEvent;
use velox_protocol::Answer;

use super::{Form, Outcome, Rows, cancel_hint, hint};
use crate::keymap::{ConfirmAction, DialogAction, Key, Keymap, Reaction};
use crate::picker::{GUTTER, View, row_of, title_line};
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::wrap::wrap;

pub(super) struct Confirm {
    title: String,
    message: Option<String>,
    /// Which answer Enter gives. It starts at No, so a stray Enter refuses.
    yes: bool,
}

impl Confirm {
    pub(super) fn new(title: &str, message: Option<String>) -> Self {
        Self {
            title: title.to_owned(),
            message,
            yes: false,
        }
    }
}

impl Form for Confirm {
    fn handle(&mut self, key: KeyEvent, _width: usize, keymap: &Keymap) -> Outcome {
        confirm_key(key, &mut self.yes, keymap)
    }

    /// A confirm has no use for pasted text.
    fn paste(&mut self, _text: &str) {}

    fn view(&self, width: usize, _rows: Rows, note: &str, keymap: &Keymap) -> View {
        let mut rows = vec![title_line(&self.title, &[note])];
        for line in self.message.iter().flat_map(|message| message.lines()) {
            let line = Line::new(vec![
                Span::new(GUTTER, Style::PLAIN),
                Span::new(line, Style::of(Role::Muted)),
            ]);
            rows.extend(wrap(&line, width));
        }
        let buttons = buttons(self.yes);
        // The cursor sits on the text of the answer Enter gives: after the spans before it.
        let before = if self.yes { 2 } else { 5 };
        let cursor_col = buttons.spans.iter().take(before).map(Span::width).sum();
        let cursor_row = rows.len();
        rows.push(buttons);
        rows.push(confirm_hint(width, keymap));
        View {
            rows,
            cursor_row,
            cursor_col,
        }
    }
}

/// Keys of a confirm, as the keymap has them: answering at once, moving between the answers,
/// and giving the one the cursor is on.
fn confirm_key(key: KeyEvent, yes: &mut bool, keymap: &Keymap) -> Outcome {
    let answer = |confirmed| Outcome::Answered(Answer::Confirm { confirmed });
    let routed = keymap.route_question(Key::from_event(key), |action| {
        Reaction::Acts(match action {
            ConfirmAction::Yes => answer(true),
            ConfirmAction::No => answer(false),
            ConfirmAction::Choose => answer(*yes),
            ConfirmAction::Toggle => {
                *yes = !*yes;
                Outcome::Open
            }
        })
    });
    routed.map_or(Outcome::Open, Outcome::from)
}

/// `▸ Yes   No`, with the marker and the accent on the answer Enter gives.
fn buttons(yes: bool) -> Line {
    let chosen = Style::of(Role::Accent).bold();
    let other = Style::PLAIN;
    let (yes_style, no_style) = if yes {
        (chosen, other)
    } else {
        (other, chosen)
    };
    let marker = |on: bool| {
        if on {
            Span::new("▸ ", Style::part(Part::Pointer).bold())
        } else {
            Span::new("  ", Style::PLAIN)
        }
    };
    Line::new(vec![
        Span::new(GUTTER, Style::PLAIN),
        marker(yes),
        Span::new("Yes", yes_style),
        Span::new("   ", Style::PLAIN),
        marker(!yes),
        Span::new("No", no_style),
    ])
}

/// The keys of a confirm, as the keymap has them: what the answers are and how to move between
/// them, then how to choose and to give up.
fn confirm_hint(width: usize, keymap: &Keymap) -> Line {
    let answers = keymap.label_pair(ConfirmAction::Yes, ConfirmAction::No);
    let long = row_of([
        keymap
            .label(ConfirmAction::Yes)
            .map(|key| format!("{key} yes")),
        keymap
            .label(ConfirmAction::No)
            .map(|key| format!("{key} no")),
        keymap
            .label(ConfirmAction::Toggle)
            .map(|key| format!("{key} move")),
        keymap
            .label(ConfirmAction::Choose)
            .map(|key| format!("{key} choose")),
        cancel_hint(keymap),
    ]);
    let short = row_of([answers, keymap.label(DialogAction::Cancel)]);
    hint(width, &long, &short)
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    fn press(code: KeyCode, yes: &mut bool) -> Outcome {
        confirm_key(
            KeyEvent::new(code, KeyModifiers::NONE),
            yes,
            &Keymap::default(),
        )
    }

    fn confirmed(outcome: &Outcome) -> Option<bool> {
        match outcome {
            Outcome::Answered(Answer::Confirm { confirmed }) => Some(*confirmed),
            Outcome::Open | Outcome::Cancelled | Outcome::Scrolled(_) | Outcome::Answered(_) => {
                None
            }
        }
    }

    #[test]
    fn enter_gives_the_answer_the_cursor_is_on_and_arrows_move_it() {
        let mut yes = false;

        assert_eq!(confirmed(&press(KeyCode::Enter, &mut yes)), Some(false));
        assert!(matches!(press(KeyCode::Right, &mut yes), Outcome::Open));
        assert_eq!(confirmed(&press(KeyCode::Enter, &mut yes)), Some(true));
        press(KeyCode::Tab, &mut yes);
        assert!(!yes);
    }

    #[test]
    fn y_and_n_answer_whatever_the_cursor_is_on() {
        let mut yes = false;

        assert_eq!(confirmed(&press(KeyCode::Char('y'), &mut yes)), Some(true));
        yes = true;
        assert_eq!(confirmed(&press(KeyCode::Char('N'), &mut yes)), Some(false));
    }

    #[test]
    fn escape_and_ctrl_c_give_up() {
        let mut yes = false;
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

        assert!(matches!(press(KeyCode::Esc, &mut yes), Outcome::Cancelled));
        assert!(matches!(
            confirm_key(ctrl_c, &mut yes, &Keymap::default()),
            Outcome::Cancelled
        ));
    }
}
