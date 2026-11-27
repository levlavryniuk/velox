//! A questionnaire: one to four questions, each on a tab of its own and answered by choosing
//! among its options or by typing an answer in the row under them, and a Submit tab that reviews
//! the answers. A single question has no tabs: answering it submits.
//!
//! The cursor on a question is on one of its rows, the options and then "Type something.". On
//! that last row the row is the editor, and keys go to the text first ("writing"); anywhere
//! else they go to the questionnaire ("browsing"). Each question can have a note, and so can the
//! questionnaire as a whole, written in an editor of its own that the note key opens. Declining
//! takes the cancel key twice in a row.

mod preview;
mod review;
mod scroll;
mod tabs;
mod view;

use crossterm::event::{KeyEvent, KeyEventKind};
use velox_protocol::{Answer, Question, QuestionAnswer, QuestionnaireAnswer};

use super::{Form, Outcome, Rows};
use crate::editor::Editor;
use crate::keymap::{
    self, Asked, DialogAction, InputAction, Key, KeyAction, Keymap, Kind, QuestionnaireAction,
    Reaction,
};
use crate::picker::View;

pub(super) struct Questionnaire {
    questions: Vec<Answering>,
    /// The tab on show: a question's index, or one past the last for the Submit tab.
    tab: usize,
    /// Whether the cancel key has had its first press, so that the next one declines.
    declining: bool,
    /// The user's note on the questionnaire as a whole.
    note: Editor,
    /// Whether keys go to the note of the tab on show.
    noting: bool,
}

/// A question, and what the user has done to it so far.
struct Answering {
    question: Question,
    /// The row the cursor is on: an option's index, or one past the last for "Type something.".
    cursor: usize,
    /// Which options are chosen; at most one on a question that is not multi-select.
    ticked: Vec<bool>,
    /// The user's own answer.
    typed: Editor,
    /// The user's note on the question, which is no answer to it.
    note: Editor,
}

impl Questionnaire {
    pub(super) fn new(questions: Vec<Question>) -> Self {
        Self {
            questions: questions.into_iter().map(Answering::new).collect(),
            tab: 0,
            declining: false,
            note: Editor::default(),
            noting: false,
        }
    }

    /// The question on show; `None` on the Submit tab.
    fn current(&self) -> Option<&Answering> {
        self.questions.get(self.tab)
    }

    fn current_mut(&mut self) -> Option<&mut Answering> {
        self.questions.get_mut(self.tab)
    }

    /// Whether there is one question only, which has no tabs and no Submit tab.
    fn is_single(&self) -> bool {
        self.questions.len() == 1
    }

    /// Whether keys go to the text of an answer: the cursor is on "Type something.".
    fn is_writing(&self) -> bool {
        self.current().is_some_and(Answering::is_writing)
    }

    /// The note the note key opens on the tab on show: the question's, or the questionnaire's on
    /// the Submit tab.
    fn note(&self) -> &Editor {
        self.current().map_or(&self.note, |question| &question.note)
    }

    /// [`note`](Self::note), to write in.
    fn note_mut(&mut self) -> &mut Editor {
        match self.questions.get_mut(self.tab) {
            Some(question) => &mut question.note,
            None => &mut self.note,
        }
    }

    /// Submits what the user answered, question by question, and their notes.
    fn submit(&self) -> Outcome {
        Outcome::Answered(Answer::Questionnaire(QuestionnaireAnswer {
            answers: self.questions.iter().map(Answering::answer).collect(),
            note: written(&self.note),
        }))
    }

    /// The question on show is answered: on to the next tab, or, with only the one question,
    /// done.
    fn advance(&mut self) -> Outcome {
        if self.is_single() {
            return self.submit();
        }
        self.tab += 1;
        Outcome::Open
    }

    /// Moves `step` tabs along, wrapping round through the Submit tab. Declines where there are
    /// no tabs.
    fn switch_tab(&mut self, step: isize) -> Reaction<Outcome> {
        if self.is_single() {
            return Reaction::Declines;
        }
        let tabs = self.questions.len() + 1;
        self.tab = (self.tab + tabs).wrapping_add_signed(step) % tabs;
        Reaction::Acts(Outcome::Open)
    }

    /// Carries out one of the questionnaire's own actions, which declines when there is
    /// nothing for it to do.
    fn perform(&mut self, action: QuestionnaireAction) -> Reaction<Outcome> {
        match action {
            QuestionnaireAction::Up => self.move_cursor(-1),
            QuestionnaireAction::Down => self.move_cursor(1),
            QuestionnaireAction::NextTab => self.switch_tab(1),
            QuestionnaireAction::PrevTab => self.switch_tab(-1),
            QuestionnaireAction::Choose => Reaction::Acts(self.choose()),
            QuestionnaireAction::Toggle => self.toggle(),
            QuestionnaireAction::Note => {
                self.noting = true;
                Reaction::Acts(Outcome::Open)
            }
        }
    }

    /// Moves the cursor `step` rows on the question on show. The Submit tab has one row.
    fn move_cursor(&mut self, step: isize) -> Reaction<Outcome> {
        let Some(question) = self.current_mut() else {
            return Reaction::Declines;
        };
        question.move_cursor(step);
        Reaction::Acts(Outcome::Open)
    }

    /// Answers the question on show with the row under the cursor, or submits from the Submit
    /// tab.
    fn choose(&mut self) -> Outcome {
        let Some(question) = self.current_mut() else {
            return self.submit();
        };
        if question.choose() {
            self.advance()
        } else {
            Outcome::Open
        }
    }

    /// Ticks the row under the cursor, or takes the tick off, on a multi-select question.
    fn toggle(&mut self) -> Reaction<Outcome> {
        match self.current_mut() {
            Some(question) if question.question.multi_select => {
                question.toggle();
                Reaction::Acts(Outcome::Open)
            }
            Some(_) | None => Reaction::Declines,
        }
    }

    /// A key while the cursor is anywhere but on "Type something.": the questionnaire's own
    /// actions, then the digits, which pick the row of their number.
    fn browse(&mut self, key: KeyEvent, keymap: &Keymap) -> Asked<Outcome> {
        if let Some(asked) =
            keymap.route_question(Key::from_event(key), |action| self.perform(action))
        {
            return asked;
        }
        let Some(digit) = Key::typed(key).and_then(|typed| typed.to_digit(10)) else {
            return Asked::Acted(Outcome::Open);
        };
        let answered = self
            .current_mut()
            .is_some_and(|question| question.pick(digit));
        Asked::Acted(if answered {
            self.advance()
        } else {
            Outcome::Open
        })
    }

    /// A key while the cursor is on "Type something.": what types text is typed, then the text's
    /// own actions, then the questionnaire's. Up on the top row of the text and down on its
    /// bottom row leave the row.
    fn write(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Asked<Outcome> {
        let Some(question) = self.current_mut() else {
            return Asked::Acted(Outcome::Open);
        };
        if let Some(typed) = Key::typed(key) {
            question.type_char(typed);
            return Asked::Acted(Outcome::Open);
        }
        let width = view::answer_width(width, question.question.multi_select);
        let key = Key::from_event(key);
        let routed = keymap.route(&keymap::WRITING_AN_ANSWER, key, |action| {
            if let Some(action) = InputAction::found_in(action) {
                self.edit(action, width)
            } else if let Some(action) = QuestionnaireAction::found_in(action) {
                self.perform(action).map(Asked::Acted)
            } else {
                // The chain holds no other Focus than the ones every question shares.
                Asked::shared(action).map_or(Reaction::Declines, Reaction::Acts)
            }
        });
        routed.unwrap_or(Asked::Acted(Outcome::Open))
    }

    /// An action on the text of the answer being written, at `width` columns of text. Enter
    /// answers with the text, and does nothing while it is blank; up and down decline at the
    /// edges of the text, which leaves the row.
    fn edit(&mut self, action: InputAction, width: usize) -> Reaction<Asked<Outcome>> {
        let Some(question) = self.current_mut() else {
            return Reaction::Declines;
        };
        let at_edge = (action == InputAction::Up && question.typed.is_on_top_row(width))
            || (action == InputAction::Down && question.typed.is_on_bottom_row(width));
        if at_edge {
            return Reaction::Declines;
        }
        if action == InputAction::Submit {
            return Reaction::Acts(Asked::Acted(self.choose()));
        }
        question.apply(action, width);
        Reaction::Acts(Asked::Acted(Outcome::Open))
    }

    /// A key while a note is written: what types text is typed, then the text's own actions.
    /// Enter and the dialog's cancel close the note; the text stays, and the note goes once it is
    /// emptied.
    fn write_note(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Asked<Outcome> {
        if let Some(typed) = Key::typed(key) {
            self.note_mut().type_char(typed);
            return Asked::Acted(Outcome::Open);
        }
        let closes: [KeyAction; 2] = [InputAction::Submit.into(), DialogAction::Cancel.into()];
        let routed = keymap.route(&keymap::WRITING_A_NOTE, Key::from_event(key), |action| {
            if closes.contains(&action) {
                self.noting = false;
                Reaction::Acts(Asked::Acted(Outcome::Open))
            } else if let Some(action) = InputAction::found_in(action) {
                self.note_mut().apply(action, width);
                Reaction::Acts(Asked::Acted(Outcome::Open))
            } else {
                // The chain holds no other Focus than the text's and the shared ones.
                Asked::shared(action).map_or(Reaction::Declines, Reaction::Acts)
            }
        });
        routed.unwrap_or(Asked::Acted(Outcome::Open))
    }
}

impl Form for Questionnaire {
    fn handle(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Outcome {
        // A repeat acts like a press, but neither counts towards a second press nor takes the
        // first away.
        let fresh = key.kind == KeyEventKind::Press;
        let armed = if fresh {
            std::mem::take(&mut self.declining)
        } else {
            self.declining
        };
        let asked = if self.noting {
            self.write_note(key, width, keymap)
        } else if self.is_writing() {
            self.write(key, width, keymap)
        } else {
            self.browse(key, keymap)
        };
        match asked {
            Asked::Acted(outcome) => outcome,
            Asked::Scrolled(way) => Outcome::Scrolled(way),
            Asked::Cancelled if fresh && armed => Outcome::Cancelled,
            Asked::Cancelled => {
                self.declining |= fresh;
                Outcome::Open
            }
        }
    }

    fn paste(&mut self, text: &str) {
        if self.noting {
            self.note_mut().paste(text);
        } else if let Some(question) = self.current_mut().filter(|question| question.is_writing()) {
            question.paste(text);
        }
    }

    fn view(&self, width: usize, rows: Rows, queue: &str, keymap: &Keymap) -> View {
        view::view(self, width, rows, queue, keymap)
    }

    fn notice(&self, keymap: &Keymap) -> Option<String> {
        if !self.declining {
            return None;
        }
        keymap
            .label(DialogAction::Cancel)
            .map(|key| format!("Press {key} again to decline the questions"))
    }
}

impl Answering {
    fn new(question: Question) -> Self {
        Self {
            ticked: vec![false; question.options.len()],
            question,
            cursor: 0,
            typed: Editor::default(),
            note: Editor::default(),
        }
    }

    /// The row of "Type something.", after the options.
    fn typed_row(&self) -> usize {
        self.question.options.len()
    }

    fn is_writing(&self) -> bool {
        self.cursor == self.typed_row()
    }

    /// The preview of the option under the cursor. Only a question that is not multi-select has
    /// previews, and "Type something." has none.
    fn preview(&self) -> Option<&str> {
        if self.question.multi_select {
            return None;
        }
        self.question.options.get(self.cursor)?.preview.as_deref()
    }

    /// What the user typed as their answer, without the blanks around it; `None` while that is
    /// nothing.
    fn typed_text(&self) -> Option<String> {
        written(&self.typed)
    }

    fn is_answered(&self) -> bool {
        self.ticked.contains(&true) || self.typed_text().is_some()
    }

    fn answer(&self) -> QuestionAnswer {
        QuestionAnswer {
            selected: self.chosen_labels().map(str::to_owned).collect(),
            typed: self.typed_text(),
            note: written(&self.note),
        }
    }

    /// The labels of the options chosen, in the order of the options.
    fn chosen_labels(&self) -> impl Iterator<Item = &str> {
        self.question
            .options
            .iter()
            .zip(&self.ticked)
            .filter(|(_, ticked)| **ticked)
            .map(|(option, _)| option.label.as_str())
    }

    /// Moves the cursor `step` rows, wrapping round.
    fn move_cursor(&mut self, step: isize) {
        let rows = self.typed_row() + 1;
        self.cursor = (self.cursor + rows).wrapping_add_signed(step) % rows;
    }

    /// Answers with the row under the cursor: chooses the option on a single-select question,
    /// finishes a multi-select one, ticking the row first when nothing is chosen yet. On "Type
    /// something." the text is the answer, and a blank one does nothing. Whether the question is
    /// answered now.
    fn choose(&mut self) -> bool {
        if self.is_writing() {
            return self.typed_text().is_some();
        }
        if self.question.multi_select {
            if !self.is_answered() {
                self.toggle();
            }
            return self.is_answered();
        }
        self.choose_only(self.cursor);
        true
    }

    /// Chooses option `index` of a single-select question, which replaces any other answer.
    fn choose_only(&mut self, index: usize) {
        self.ticked.fill(false);
        if let Some(ticked) = self.ticked.get_mut(index) {
            *ticked = true;
        }
        self.typed.clear();
    }

    /// Ticks the option under the cursor, or takes the tick off.
    fn toggle(&mut self) {
        if let Some(ticked) = self.ticked.get_mut(self.cursor) {
            *ticked = !*ticked;
        }
    }

    /// What the digit `digit` does: the row of that number gets the cursor and, for an option,
    /// what Enter (single-select) or a tick (multi-select) does to it. Whether that answers the
    /// question.
    fn pick(&mut self, digit: u32) -> bool {
        let Some(row) = usize::try_from(digit)
            .ok()
            .and_then(|digit| digit.checked_sub(1))
        else {
            return false;
        };
        if row > self.typed_row() {
            return false;
        }
        self.cursor = row;
        if row == self.typed_row() {
            return false;
        }
        if self.question.multi_select {
            self.toggle();
            return false;
        }
        self.choose_only(row);
        true
    }

    fn type_char(&mut self, typed: char) {
        self.typed.type_char(typed);
        self.typed_over();
    }

    fn paste(&mut self, text: &str) {
        self.typed.paste(text);
        self.typed_over();
    }

    fn apply(&mut self, action: InputAction, width: usize) {
        self.typed.apply(action, width);
        self.typed_over();
    }

    /// On a single-select question, text typed is the answer instead of a choice.
    fn typed_over(&mut self) {
        if !self.question.multi_select && self.typed_text().is_some() {
            self.ticked.fill(false);
        }
    }
}

/// What is written in `editor`, without the blanks around it; `None` while that is nothing.
fn written(editor: &Editor) -> Option<String> {
    let text = editor.expanded_text();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The first line of `text`, with `…` when there is more.
fn first_line(text: &str) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{first}…")
    } else {
        first.to_owned()
    }
}
