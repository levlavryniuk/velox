//! The questions plugins put to the user: a choice, a yes or no, a line of text, a
//! questionnaire. Each takes the editor's place while it is the one being asked, and ends in an
//! answer, a cancel or, when the plugin set a limit, a timeout.
//!
//! Each kind of dialog is a module of its own behind [`Form`]: it takes keys and pastes, draws
//! itself, and says when it is done. What every kind shares (the queue, the clock, telling the
//! plugin) is [`PluginDialog`]'s.

mod confirm;
mod input;
mod questionnaire;
mod select;

use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;
use velox_engine::DialogRequest;
use velox_protocol::{Answer, Dialog, DialogKind};

use crate::keymap::{Asked, DialogAction, Keymap};
use crate::picker::{GUTTER, View};
use crate::scroll::Way;
use crate::style::{Line, Role, Style};

use confirm::Confirm;
use input::Input;
use questionnaire::Questionnaire;
use select::Select;

/// The kinds of dialog the TUI draws: what it says it draws when it takes the Core's `Ui`.
pub const DIALOG_KINDS: [DialogKind; 5] = DialogKind::ALL;

/// What a key did to a dialog.
pub(crate) enum Outcome {
    /// The dialog is still open.
    Open,
    /// The user answered.
    Answered(Answer),
    /// The user gave up.
    Cancelled,
    /// The dialog is still open, and the conversation behind it scrolls this way.
    Scrolled(Way),
}

impl From<Asked<Self>> for Outcome {
    fn from(asked: Asked<Self>) -> Self {
        match asked {
            Asked::Acted(outcome) => outcome,
            Asked::Cancelled => Self::Cancelled,
            Asked::Scrolled(way) => Self::Scrolled(way),
        }
    }
}

/// The rows a dialog has to be drawn in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rows {
    /// What is left of the screen below what sits above the dialog, the footer's row included.
    pub(crate) spare: usize,
    /// The whole screen's.
    pub(crate) screen: usize,
}

impl Rows {
    /// The whole of a screen `height` rows tall, with nothing above or below the dialog.
    pub(crate) fn whole(height: usize) -> Self {
        Self {
            spare: height,
            screen: height,
        }
    }
}

/// One kind of dialog while the user works on it: it holds all of what they have done so far.
pub(crate) trait Form {
    /// Takes `key`, on a terminal `width` columns wide.
    fn handle(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Outcome;

    /// Takes pasted text, where the form has somewhere to put it.
    fn paste(&mut self, text: &str);

    /// The form as rows for a terminal `width` columns wide, in `rows`, with `note` (such as the
    /// queue) beside its first line.
    fn view(&self, width: usize, rows: Rows, note: &str, keymap: &Keymap) -> View;

    /// What goes in the footer's place while the form waits for a second press of a key.
    fn notice(&self, _keymap: &Keymap) -> Option<String> {
        None
    }
}

/// The form that puts `dialog` to the user.
pub(crate) fn form(dialog: &Dialog) -> Box<dyn Form> {
    match dialog {
        Dialog::Select { title, options } => Box::new(Select::new(title, options)),
        Dialog::Confirm { title, message } => Box::new(Confirm::new(title, message.clone())),
        Dialog::Input { title, placeholder } => Box::new(Input::new(title, placeholder.clone())),
        Dialog::Secret { title } => Box::new(Input::secret(title)),
        Dialog::Questionnaire { questions } => Box::new(Questionnaire::new(questions.clone())),
    }
}

/// A question a plugin is waiting on.
pub(crate) struct PluginDialog {
    request: DialogRequest,
    form: Box<dyn Form>,
    /// When the user runs out of time. Starts counting once the dialog is shown, not when the
    /// plugin asked: one that waits its turn behind others has all its time.
    deadline: Option<Instant>,
}

impl PluginDialog {
    /// The dialog that puts `request` to the user.
    pub(crate) fn new(request: DialogRequest) -> Self {
        Self {
            form: form(&request.dialog),
            request,
            deadline: None,
        }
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

    /// What goes in the footer's place while the dialog waits for a second press of a key.
    pub(crate) fn notice(&self, keymap: &Keymap) -> Option<String> {
        self.form.notice(keymap)
    }

    /// The dialog as rows for a terminal `width` columns wide, in `rows`, the first of `queued`
    /// dialogs waiting, at time `now`.
    pub(crate) fn view(
        &self,
        width: usize,
        rows: Rows,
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
        self.form.view(width, rows, &note, keymap)
    }
}

/// `{key} cancel`, with the key the keymap gives up a question with.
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
    use super::*;

    #[test]
    fn the_countdown_rounds_up_and_switches_to_minutes_past_two() {
        let left = |millis| countdown(Duration::from_millis(millis));

        assert_eq!(left(45_000), "45s left");
        assert_eq!(left(1_200), "2s left");
        assert_eq!(left(0), "0s left");
        assert_eq!(left(125_000), "2m 05s left");
    }
}
