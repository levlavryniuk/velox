//! The questions plugins put to the user: a choice, a yes or no, a line of text. Each takes the
//! editor's place while it is the one being asked, and ends in an answer, a cancel or, when the
//! plugin set a limit, a timeout.

use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;
use velox_engine::DialogRequest;
use velox_protocol::{Answer, Dialog, DialogKind};

use crate::editor::{Editor, Keyed};
use crate::keymap::{Asked, ConfirmAction, DialogAction, InputAction, Key, Keymap, Reaction};
use crate::picker::{Entry, GUTTER, Pick, Picker, View, row_of, title_line};
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::wrap::wrap;

/// The kinds of dialog the TUI draws: what it says it draws when it takes the Core's `Ui`.
pub const DIALOG_KINDS: [DialogKind; 4] = [
    DialogKind::Select,
    DialogKind::Confirm,
    DialogKind::Input,
    DialogKind::Secret,
];

/// What a key did to a dialog.
pub(crate) enum Outcome {
    /// The dialog is still open.
    Open,
    /// The user answered.
    Answered(Answer),
    /// The user gave up.
    Cancelled,
}

/// What the form of a dialog holds while the user works on it.
pub(crate) enum Form {
    /// A choice, as the index of the option in the plugin's list.
    Select(Picker<usize>),
    Confirm {
        title: String,
        message: Option<String>,
        /// Which answer Enter gives. It starts at No, so a stray Enter refuses.
        yes: bool,
    },
    Input {
        title: String,
        placeholder: Option<String>,
        editor: Editor,
        /// Whether what is typed is shown as dots: a secret.
        masked: bool,
    },
}

impl Form {
    /// The form that puts `dialog` to the user; `None` for a kind the TUI does not draw, which
    /// is never in [`DIALOG_KINDS`].
    pub(crate) fn new(dialog: &Dialog) -> Option<Self> {
        Some(match dialog {
            Dialog::Select { title, options } => {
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
                Self::Select(Picker::new(title, entries, 0))
            }
            Dialog::Confirm { title, message } => Self::Confirm {
                title: title.clone(),
                message: message.clone(),
                yes: false,
            },
            Dialog::Input { title, placeholder } => Self::input(title, placeholder.clone(), false),
            Dialog::Secret { title } => Self::input(title, None, true),
            Dialog::Questionnaire { .. } => return None,
        })
    }

    fn input(title: &str, placeholder: Option<String>, masked: bool) -> Self {
        Self::Input {
            title: title.to_owned(),
            placeholder,
            editor: Editor::default(),
            masked,
        }
    }

    pub(crate) fn handle(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Outcome {
        match self {
            Self::Select(picker) => match picker.handle(key, keymap) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Cancelled,
                Pick::Chosen(index) => Outcome::Answered(Answer::Select { index }),
            },
            Self::Confirm { yes, .. } => confirm_key(key, yes, keymap),
            Self::Input { editor, masked, .. } => match editor.on_key(key, width, keymap) {
                Keyed::Edited => Outcome::Open,
                Keyed::Submitted(text) if *masked => Outcome::Answered(Answer::Secret { text }),
                Keyed::Submitted(text) => Outcome::Answered(Answer::Input { text }),
                Keyed::Cancelled => Outcome::Cancelled,
            },
        }
    }

    /// Adds pasted text to the filter or the input; a confirm has no use for it.
    pub(crate) fn paste(&mut self, text: &str) {
        match self {
            Self::Select(picker) => picker.paste(text),
            Self::Input { editor, .. } => editor.paste(text),
            Self::Confirm { .. } => {}
        }
    }

    /// The form as rows for a terminal `width` columns wide and `height` rows tall, with `note`
    /// beside the title.
    pub(crate) fn view(&self, width: usize, height: usize, note: &str, keymap: &Keymap) -> View {
        match self {
            Self::Select(picker) => picker.view_noted(width, height, note, keymap),
            Self::Confirm {
                title,
                message,
                yes,
            } => confirm_view(title, message.as_deref(), *yes, note, width, keymap),
            Self::Input {
                title,
                placeholder,
                editor,
                masked,
            } => input_view(
                title,
                placeholder.as_deref(),
                editor,
                *masked,
                note,
                width,
                keymap,
            ),
        }
    }
}

/// A question a plugin is waiting on.
pub(crate) struct PluginDialog {
    request: DialogRequest,
    form: Form,
    /// When the user runs out of time. Starts counting once the dialog is shown, not when the
    /// plugin asked: one that waits its turn behind others has all its time.
    deadline: Option<Instant>,
}

impl PluginDialog {
    /// The dialog that puts `request` to the user; `None` for a kind the TUI does not draw.
    pub(crate) fn new(request: DialogRequest) -> Option<Self> {
        Some(Self {
            form: Form::new(&request.dialog)?,
            request,
            deadline: None,
        })
    }

    /// Notes that the dialog is now on show, and starts its clock if it has a limit, once.
    pub(crate) fn show(&mut self, now: Instant) {
        self.request.mark_shown();
        if self.deadline.is_none() {
            self.deadline = self.request.timeout.map(|limit| now + limit);
        }
    }

    pub(crate) fn is_timed_out(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    /// Whether the plugin has stopped waiting for an answer.
    pub(crate) fn is_abandoned(&self) -> bool {
        self.request.is_abandoned()
    }

    /// Gives the plugin `answer`.
    pub(crate) fn answer(self, answer: Answer) {
        self.request.answer(answer);
    }

    /// Tells the plugin the user dismissed the dialog.
    pub(crate) fn cancel(self) {
        self.request.cancel();
    }

    /// Tells the plugin the user ran out of time.
    pub(crate) fn time_out(self) {
        self.request.time_out();
    }

    pub(crate) fn handle(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Outcome {
        self.form.handle(key, width, keymap)
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.form.paste(text);
    }

    /// The dialog as rows for a terminal `width` columns wide and `height` rows tall, the
    /// first of `queued` dialogs waiting, at time `now`.
    pub(crate) fn view(
        &self,
        width: usize,
        height: usize,
        queued: usize,
        now: Instant,
        keymap: &Keymap,
    ) -> View {
        let queue = (queued > 1).then(|| format!("dialog 1 of {queued}"));
        let countdown = self
            .deadline
            .map(|deadline| countdown(deadline.saturating_duration_since(now)));
        let note = [queue, countdown]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        self.form.view(width, height, &note, keymap)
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
    match routed {
        Some(Asked::Acted(outcome)) => outcome,
        Some(Asked::Cancelled) => Outcome::Cancelled,
        None => Outcome::Open,
    }
}

fn confirm_view(
    title: &str,
    message: Option<&str>,
    yes: bool,
    note: &str,
    width: usize,
    keymap: &Keymap,
) -> View {
    let mut rows = vec![title_line(title, &[note])];
    for line in message.iter().flat_map(|message| message.lines()) {
        let line = Line::new(vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new(line, Style::of(Role::Muted)),
        ]);
        rows.extend(wrap(&line, width));
    }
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
    let buttons = Line::new(vec![
        Span::new(GUTTER, Style::PLAIN),
        marker(yes),
        Span::new("Yes", yes_style),
        Span::new("   ", Style::PLAIN),
        marker(!yes),
        Span::new("No", no_style),
    ]);
    // The cursor sits on the text of the answer Enter gives: after the spans before it.
    let before = if yes { 2 } else { 5 };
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

/// What a secret shows in place of each character typed.
const MASK: char = '•';

fn input_view(
    title: &str,
    placeholder: Option<&str>,
    editor: &Editor,
    masked: bool,
    note: &str,
    width: usize,
    keymap: &Keymap,
) -> View {
    let rule = Line::styled(&"─".repeat(width), Style::part(Part::Border));
    let mut rows = vec![title_line(title, &[note]), rule.clone()];
    let mut view = if masked {
        masked_view(editor, width)
    } else {
        editor.view(width)
    };
    if let (true, Some(placeholder)) = (editor.text().is_empty(), placeholder) {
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

/// The rows of `editor` with every character shown as a dot, and the cursor at the end.
fn masked_view(editor: &Editor, width: usize) -> crate::editor::View {
    let mut dots = Editor::default();
    dots.replace(&MASK.to_string().repeat(editor.text().chars().count()));
    dots.view(width)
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

fn cancel_hint(keymap: &Keymap) -> Option<String> {
    keymap
        .label(DialogAction::Cancel)
        .map(|key| format!("{key} cancel"))
}

/// The line of keys at the bottom of a dialog: `long`, or `short` where there is no room.
fn hint(width: usize, long: &str, short: &str) -> Line {
    let text = if width >= GUTTER.len() + long.chars().count() {
        long
    } else {
        short
    };
    Line::styled(&format!("{GUTTER}{text}"), Style::of(Role::Dim))
}

/// How much time is left, as `45s left` or `2m 05s left`.
fn countdown(left: Duration) -> String {
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    if seconds >= 120 {
        format!("{}m {:02}s left", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s left")
    }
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
            Outcome::Open | Outcome::Cancelled | Outcome::Answered(_) => None,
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

    #[test]
    fn the_countdown_rounds_up_and_switches_to_minutes_past_two() {
        let left = |millis| countdown(Duration::from_millis(millis));

        assert_eq!(left(45_000), "45s left");
        assert_eq!(left(1_200), "2s left");
        assert_eq!(left(0), "0s left");
        assert_eq!(left(125_000), "2m 05s left");
    }
}
