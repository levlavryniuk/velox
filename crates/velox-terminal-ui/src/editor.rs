//! The multi-line editor: text, a cursor, history, and the rows they draw as.
//!
//! The cursor is a byte offset that always sits on a grapheme boundary. Long lines wrap by
//! columns, not at words, so a cursor position maps to a screen position by arithmetic.

use std::collections::BTreeMap;
use std::ops::Range;

use crossterm::event::KeyEvent;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use velox_protocol::{Image, TextWithImages};

use crate::keymap::{Asked, InputAction, Key, Keymap, Reaction};
use crate::scroll::Way;
use crate::style::{Line, Span, Style, sanitize};

/// Blank columns left of the text.
pub(crate) const PAD: usize = 1;
/// The columns a tab takes, wherever it falls.
const TAB_COLUMNS: usize = 4;
/// The most rows the editor shows; beyond that it scrolls to keep the cursor in view.
const MAX_ROWS: usize = 8;

/// What a key did to an editor that is a form on its own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Keyed {
    /// The text may have changed, and the form goes on.
    Edited,
    /// The text was submitted.
    Submitted(String),
    /// The form was given up.
    Cancelled,
    /// The conversation behind the form scrolls, this way.
    Scrolled(Way),
}

/// The text being typed.
#[derive(Default)]
pub(crate) struct Editor {
    text: String,
    cursor: usize,
    /// The column vertical moves aim for, so a short row does not pull the cursor left for good.
    goal_col: Option<usize>,
    history: Vec<String>,
    recall: Option<Recall>,
    /// The full text behind each visible large-paste marker, oldest first.
    pastes: Vec<String>,
    /// The images attached to this draft, by the number of their `[image N]` token. One whose
    /// token was deleted stays here until the draft is sent or cleared.
    images: BTreeMap<u32, Image>,
    /// The highest number an image of this draft ever had, so that a deleted token's number is
    /// not given out again.
    last_image: u32,
}

/// A history entry on show in place of what was being typed.
struct Recall {
    index: usize,
    draft: String,
}

/// What the editor draws: its rows, and where the cursor is among them.
pub(crate) struct View {
    pub(crate) rows: Vec<Line>,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
}

impl Editor {
    /// An editor whose history starts with `entries`, oldest first.
    pub(crate) fn with_history(entries: impl IntoIterator<Item = String>) -> Self {
        Self {
            history: entries.into_iter().collect(),
            ..Self::default()
        }
    }

    /// What is being typed.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Replaces what is being typed with `text`, the cursor at its end. The images stay: the
    /// ones whose token is no longer in `text` are not sent.
    pub(crate) fn replace(&mut self, text: &str) {
        self.pastes.clear();
        text.clone_into(&mut self.text);
        self.cursor = self.text.len();
        self.edited();
    }

    /// Replaces the visible text without losing large pastes it already refers to.
    pub(crate) fn replace_preserving_pastes(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.cursor = self.text.len();
        self.edited();
    }

    /// Replaces everything with `message`: its text, with the cursor at its end, and its images.
    pub(crate) fn load(&mut self, message: TextWithImages) {
        self.clear();
        self.last_image = message.images.keys().next_back().copied().unwrap_or(0);
        self.images = message.images;
        self.replace_preserving_pastes(&message.text);
    }

    pub(crate) fn clear(&mut self) {
        self.pastes.clear();
        self.images.clear();
        self.last_image = 0;
        self.text.clear();
        self.cursor = 0;
        self.edited();
    }

    /// Puts `message` before everything in the editor, set apart from it by a blank line. Its
    /// images are renumbered after the ones the draft has had, so that no token changes
    /// meaning. The cursor stays on the same character, or goes to the end of `message` when
    /// there is nothing else.
    pub(crate) fn prepend(&mut self, message: TextWithImages) {
        let message = message.shifted(self.last_image);
        self.last_image = message
            .images
            .keys()
            .next_back()
            .copied()
            .unwrap_or(self.last_image);
        self.images.extend(message.images);
        let separator = if self.text.is_empty() { "" } else { "\n\n" };
        let prefix = format!("{}{separator}", message.text);
        self.text.insert_str(0, &prefix);
        self.cursor += prefix.len();
        self.edited();
    }

    /// Attaches `image` to the draft under the next number, with its token at the cursor.
    pub(crate) fn attach(&mut self, image: Image) {
        self.last_image = self.last_image.saturating_add(1);
        self.images.insert(self.last_image, image);
        self.insert(&format!("[image {}]", self.last_image));
    }

    /// Inserts pasted text at the cursor.
    pub(crate) fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let clean: Vec<String> = text.split('\n').map(sanitize).collect();
        let text = clean.join("\n");
        let lines = text.lines().count();
        if lines > 10 || text.len() > 1_000 {
            self.pastes.push(text);
            let marker = format!("[paste #{} +{lines} lines]", self.pastes.len());
            self.insert(&marker);
        } else {
            self.insert(&text);
        }
    }

    /// Applies `action`; returns the message when the action submits it.
    pub(crate) fn apply(&mut self, action: InputAction, width: usize) -> Option<TextWithImages> {
        match action {
            InputAction::Submit => return self.submit(),
            InputAction::Newline => self.insert("\n"),
            InputAction::Left => self.move_to(self.previous_boundary()),
            InputAction::Right => self.move_to(self.next_boundary()),
            InputAction::Up => self.up(text_width(width)),
            InputAction::Down => self.down(text_width(width)),
            InputAction::WordLeft => self.move_to(self.word_start()),
            InputAction::WordRight => self.move_to(self.word_end()),
            InputAction::LineStart => self.move_to(self.line_start()),
            InputAction::LineEnd => self.move_to(self.line_end()),
            InputAction::DeleteBack => self.delete(self.previous_boundary(), self.cursor),
            InputAction::DeleteForward => self.delete(self.cursor, self.next_boundary()),
            InputAction::DeleteWordBack => self.delete(self.word_kill_start(), self.cursor),
            InputAction::DeleteToLineStart => self.delete(self.line_start(), self.cursor),
            InputAction::DeleteToLineEnd => self.delete(self.cursor, self.line_end()),
        }
        None
    }

    /// Applies `key` as the keymap has it for a form that is only an editor: an input action, the
    /// dialog's cancel, or else text typed.
    pub(crate) fn on_key(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Keyed {
        let routed = keymap.route_question(Key::from_event(key), |action: InputAction| {
            Reaction::Acts(self.apply(action, width))
        });
        match routed {
            Some(Asked::Acted(Some(message))) => return Keyed::Submitted(message.text),
            Some(Asked::Acted(None)) => return Keyed::Edited,
            Some(Asked::Cancelled) => return Keyed::Cancelled,
            Some(Asked::Scrolled(way)) => return Keyed::Scrolled(way),
            None => {}
        }
        if let Some(typed) = Key::typed(key) {
            self.type_char(typed);
        }
        Keyed::Edited
    }

    /// Types `c` at the cursor.
    pub(crate) fn type_char(&mut self, c: char) {
        self.insert(&sanitize(&c.to_string()));
    }

    /// Recalls an older message from the history, when the cursor is on the top row of what is
    /// being typed. Whether it did.
    pub(crate) fn recall_older_from_top(&mut self, width: usize) -> bool {
        let on_top = self.is_on_top_row(width);
        if on_top {
            self.recall_older();
        }
        on_top
    }

    /// Recalls a newer message from the history, when the cursor is on the bottom row of what
    /// is being typed. Whether it did.
    pub(crate) fn recall_newer_from_bottom(&mut self, width: usize) -> bool {
        let on_bottom = self.is_on_bottom_row(width);
        if on_bottom {
            self.recall_newer();
        }
        on_bottom
    }

    /// Whether the cursor is on the top row of what is being typed, for a terminal `width` wide.
    pub(crate) fn is_on_top_row(&self, width: usize) -> bool {
        self.cursor_row(width).0 == 0
    }

    /// Whether the cursor is on the bottom row of what is being typed, for a terminal `width`
    /// wide.
    pub(crate) fn is_on_bottom_row(&self, width: usize) -> bool {
        let (row, rows) = self.cursor_row(width);
        row + 1 == rows
    }

    /// The editor's rows for a terminal `width` columns wide.
    pub(crate) fn view(&self, width: usize) -> View {
        let rows = layout(&self.text, text_width(width));
        let (cursor_row, cursor_col) = self.position(&rows);
        let top = (cursor_row + 1).saturating_sub(MAX_ROWS);
        let pad = " ".repeat(PAD);
        let lines = rows
            .iter()
            .skip(top)
            .take(MAX_ROWS)
            .map(|row| {
                let text = self.text.get(row.clone()).unwrap_or_default();
                Line::new(vec![
                    Span::new(&pad, Style::PLAIN),
                    Span::new(&text.replace('\t', &" ".repeat(TAB_COLUMNS)), Style::PLAIN),
                ])
            })
            .collect();
        View {
            rows: lines,
            cursor_row: cursor_row - top,
            cursor_col: cursor_col + PAD,
        }
    }

    fn submit(&mut self) -> Option<TextWithImages> {
        let message = self.message();
        if message.text.is_empty() {
            return None;
        }
        self.clear();
        if self.history.last() != Some(&message.text) {
            self.history.push(message.text.clone());
        }
        Some(message)
    }

    /// What is being typed, as a message: the text trimmed, with every large paste in full, and
    /// the images whose token is still in it.
    fn message(&self) -> TextWithImages {
        TextWithImages {
            text: self.expanded_text().trim().to_owned(),
            images: self.images.clone(),
        }
        .without_orphans()
    }

    /// The unsent draft as it is, untrimmed: what is kept across a restart.
    pub(crate) fn draft(&self) -> TextWithImages {
        TextWithImages {
            text: self.expanded_text(),
            images: self.images.clone(),
        }
        .without_orphans()
    }

    /// What is being typed, with every large paste in full where its marker stands.
    pub(crate) fn expanded_text(&self) -> String {
        self.pastes
            .iter()
            .enumerate()
            .fold(self.text.clone(), |text, (index, pasted)| {
                text.replace(
                    &format!("[paste #{} +{} lines]", index + 1, pasted.lines().count()),
                    pasted,
                )
            })
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.edited();
    }

    fn delete(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.cursor = from;
        self.edited();
    }

    fn move_to(&mut self, cursor: usize) {
        self.cursor = cursor;
        self.goal_col = None;
    }

    /// Whatever changed the text, the cursor's column is its own again, and a recalled entry
    /// is now just text.
    fn edited(&mut self) {
        self.goal_col = None;
        self.recall = None;
    }

    fn previous_boundary(&self) -> usize {
        self.text
            .get(..self.cursor)
            .and_then(|before| before.grapheme_indices(true).next_back())
            .map_or(0, |(start, _)| start)
    }

    fn next_boundary(&self) -> usize {
        let next = self
            .text
            .get(self.cursor..)
            .and_then(|after| after.graphemes(true).next());
        self.cursor + next.map_or(0, str::len)
    }

    fn line_start(&self) -> usize {
        self.text
            .get(..self.cursor)
            .and_then(|before| before.rfind('\n'))
            .map_or(0, |newline| newline + 1)
    }

    fn line_end(&self) -> usize {
        self.text
            .get(self.cursor..)
            .and_then(|after| after.find('\n'))
            .map_or(self.text.len(), |newline| self.cursor + newline)
    }

    /// Where deleting a word back goes to: the start of the word before the cursor, taking the
    /// whitespace in front of it with it.
    fn word_kill_start(&self) -> usize {
        let start = self.word_start();
        let before = self.text.get(..start).unwrap_or_default();
        before.trim_end().len()
    }

    /// The start of the word before the cursor.
    fn word_start(&self) -> usize {
        let before = self.text.get(..self.cursor).unwrap_or_default();
        let word = before.trim_end();
        let start = word.trim_end_matches(|c: char| !c.is_whitespace());
        start.len()
    }

    /// The end of the word after the cursor.
    fn word_end(&self) -> usize {
        let after = self.text.get(self.cursor..).unwrap_or_default();
        let word = after.trim_start();
        let rest = word.trim_start_matches(|c: char| !c.is_whitespace());
        self.text.len() - rest.len()
    }

    /// The cursor's row and column in `rows`: the last row that starts at or before it, so the
    /// cursor at a wrap point is at the start of the next row.
    fn position(&self, rows: &[Range<usize>]) -> (usize, usize) {
        let row = rows
            .iter()
            .rposition(|row| row.start <= self.cursor)
            .unwrap_or(0);
        let start = rows.get(row).map_or(0, |row| row.start);
        let col = self
            .text
            .get(start..self.cursor)
            .map_or(0, |before| before.graphemes(true).map(columns).sum());
        (row, col)
    }

    /// The row the cursor is on, and how many rows the text takes, for a terminal `width` wide.
    fn cursor_row(&self, width: usize) -> (usize, usize) {
        let rows = layout(&self.text, text_width(width));
        (self.position(&rows).0, rows.len())
    }

    fn up(&mut self, width: usize) {
        let rows = layout(&self.text, width);
        let (row, col) = self.position(&rows);
        if let Some(above) = row.checked_sub(1) {
            self.move_vertically(&rows, above, col);
        }
    }

    fn down(&mut self, width: usize) {
        let rows = layout(&self.text, width);
        let (row, col) = self.position(&rows);
        if row + 1 < rows.len() {
            self.move_vertically(&rows, row + 1, col);
        }
    }

    /// Moves to `row`, as near the goal column as the row reaches.
    fn move_vertically(&mut self, rows: &[Range<usize>], row: usize, col: usize) {
        let goal = *self.goal_col.get_or_insert(col);
        let range = rows.get(row).cloned().unwrap_or(0..0);
        let text = self.text.get(range.clone()).unwrap_or_default();
        let mut used = 0;
        let mut offset = range.start;
        for grapheme in text.graphemes(true) {
            if used + columns(grapheme) > goal {
                break;
            }
            used += columns(grapheme);
            offset += grapheme.len();
        }
        self.cursor = offset;
    }

    fn recall_older(&mut self) {
        let index = match &self.recall {
            Some(recall) => recall.index.saturating_sub(1),
            None if self.history.is_empty() => return,
            None => self.history.len() - 1,
        };
        let draft = self
            .recall
            .take()
            .map_or_else(|| std::mem::take(&mut self.text), |recall| recall.draft);
        self.show_recalled(index, draft);
    }

    fn recall_newer(&mut self) {
        let Some(recall) = self.recall.take() else {
            return;
        };
        if self.history.get(recall.index + 1).is_some() {
            self.show_recalled(recall.index + 1, recall.draft);
        } else {
            self.text = recall.draft;
            self.cursor = self.text.len();
        }
    }

    fn show_recalled(&mut self, index: usize, draft: String) {
        self.text = self.history.get(index).cloned().unwrap_or_default();
        self.cursor = self.text.len();
        self.goal_col = None;
        self.recall = Some(Recall { index, draft });
    }
}

/// The columns `grapheme` takes on screen.
fn columns(grapheme: &str) -> usize {
    if grapheme == "\t" {
        TAB_COLUMNS
    } else {
        grapheme.width()
    }
}

/// The columns the text may use: the padding on the left, and a column on the right for the
/// cursor to sit in when a row is full.
fn text_width(width: usize) -> usize {
    width.saturating_sub(PAD + 1).max(1)
}

/// The byte ranges of the rows `text` takes at `width` columns. Every line break starts a row,
/// and a line wraps where it runs out of columns.
fn layout(text: &str, width: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut offset = 0;
    for line in text.split('\n') {
        let mut start = offset;
        let mut used = 0;
        for (index, grapheme) in line.grapheme_indices(true) {
            let taken = columns(grapheme);
            if used > 0 && used + taken > width {
                rows.push(start..offset + index);
                start = offset + index;
                used = 0;
            }
            used += taken;
        }
        rows.push(start..offset + line.len());
        offset += line.len() + 1;
    }
    rows
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    const WIDTH: usize = 12;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn with(modifiers: KeyModifiers, code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn type_text(editor: &mut Editor, text: &str) {
        for c in text.chars() {
            if c == '\n' {
                editor.on_key(
                    with(KeyModifiers::SHIFT, KeyCode::Enter),
                    WIDTH,
                    &Keymap::default(),
                );
            } else {
                editor.on_key(key(KeyCode::Char(c)), WIDTH, &Keymap::default());
            }
        }
    }

    fn press(editor: &mut Editor, code: KeyCode) -> Option<String> {
        submitted(editor.on_key(key(code), WIDTH, &Keymap::default()))
    }

    fn submitted(keyed: Keyed) -> Option<String> {
        match keyed {
            Keyed::Submitted(text) => Some(text),
            Keyed::Edited | Keyed::Cancelled | Keyed::Scrolled(_) => None,
        }
    }

    fn rows(editor: &Editor) -> Vec<String> {
        editor.view(WIDTH).rows.iter().map(Line::text).collect()
    }

    #[test]
    fn typing_inserts_at_the_cursor() {
        let mut editor = Editor::default();
        type_text(&mut editor, "hllo");
        press(&mut editor, KeyCode::Left);
        press(&mut editor, KeyCode::Left);
        press(&mut editor, KeyCode::Left);
        type_text(&mut editor, "e");

        assert_eq!(rows(&editor), [" hello"]);
        assert_eq!(editor.view(WIDTH).cursor_col, 3);
    }

    #[test]
    fn text_prepended_goes_first_with_a_blank_line_and_leaves_the_cursor_on_its_character() {
        let mut editor = Editor::default();
        type_text(&mut editor, "typing");
        press(&mut editor, KeyCode::Left);

        editor.prepend(TextWithImages::new("restored"));

        assert_eq!(rows(&editor), [" restored", " ", " typing"]);
        let view = editor.view(20);
        assert_eq!((view.cursor_row, view.cursor_col), (2, 1 + "typin".len()));
    }

    #[test]
    fn text_prepended_to_an_empty_editor_is_all_there_is() {
        let mut editor = Editor::default();

        editor.prepend(TextWithImages::new("restored"));

        assert_eq!(rows(&editor), [" restored"]);
        assert_eq!(editor.view(20).cursor_col, 1 + "restored".len());
    }

    fn image(byte: u8) -> Image {
        Image { data: vec![byte] }
    }

    #[test]
    fn each_attached_image_takes_the_next_number_at_the_cursor() {
        let mut editor = Editor::default();
        type_text(&mut editor, "ab");
        press(&mut editor, KeyCode::Left);

        editor.attach(image(1));
        editor.attach(image(2));

        assert_eq!(editor.text(), "a[image 1][image 2]b");
        let numbers: Vec<_> = editor.draft().images.into_keys().collect();
        assert_eq!(numbers, [1, 2]);
    }

    #[test]
    fn a_deleted_tokens_number_is_not_given_out_again_and_its_image_is_not_sent() {
        let mut editor = Editor::default();
        editor.attach(image(1));
        editor.attach(image(2));
        editor.replace("[image 2]");
        editor.attach(image(3));
        type_text(&mut editor, " and [image 5]");

        let sent = editor.apply(InputAction::Submit, WIDTH).unwrap();

        assert_eq!(sent.text, "[image 2][image 3] and [image 5]");
        let images: Vec<_> = sent.images.into_iter().collect();
        assert_eq!(images, [(2, image(2)), (3, image(3))]);
        editor.attach(image(4));
        assert_eq!(
            editor.text(),
            "[image 1]",
            "sending starts the numbers again"
        );
    }

    #[test]
    fn prepended_images_are_numbered_after_the_ones_the_draft_has_had() {
        let mut editor = Editor::default();
        editor.attach(image(1));
        let steer = TextWithImages::new("see [image 1]").with_image(1, image(9));

        editor.prepend(steer);

        assert_eq!(editor.text(), "see [image 2]\n\n[image 1]");
        let draft = editor.draft();
        assert_eq!(draft.images.get(&1), Some(&image(1)));
        assert_eq!(draft.images.get(&2), Some(&image(9)));
    }

    #[test]
    fn loading_a_message_continues_its_numbering() {
        let mut editor = Editor::default();
        editor.attach(image(1));

        editor.load(TextWithImages::new("[image 4]").with_image(4, image(4)));
        editor.attach(image(5));

        assert_eq!(editor.text(), "[image 4][image 5]");
    }

    #[test]
    fn enter_submits_and_clears() {
        let mut editor = Editor::default();
        type_text(&mut editor, "  hi there ");

        assert_eq!(
            press(&mut editor, KeyCode::Enter),
            Some("hi there".to_owned())
        );
        assert_eq!(rows(&editor), [" "]);
    }

    #[test]
    fn enter_on_blank_text_submits_nothing() {
        let mut editor = Editor::default();
        type_text(&mut editor, "   ");

        assert_eq!(press(&mut editor, KeyCode::Enter), None);
    }

    #[test]
    fn shift_alt_and_ctrl_j_start_a_new_line() {
        let mut editor = Editor::default();
        type_text(&mut editor, "a");
        editor.on_key(
            with(KeyModifiers::SHIFT, KeyCode::Enter),
            WIDTH,
            &Keymap::default(),
        );
        type_text(&mut editor, "b");
        editor.on_key(
            with(KeyModifiers::ALT, KeyCode::Enter),
            WIDTH,
            &Keymap::default(),
        );
        type_text(&mut editor, "c");
        editor.on_key(
            with(KeyModifiers::CONTROL, KeyCode::Char('j')),
            WIDTH,
            &Keymap::default(),
        );

        assert_eq!(rows(&editor), [" a", " b", " c", " "]);
    }

    #[test]
    fn a_long_line_wraps_by_columns_and_the_cursor_follows() {
        let mut editor = Editor::default();
        type_text(&mut editor, "abcdefghijklmn");

        assert_eq!(rows(&editor), [" abcdefghij", " klmn"]);
        let view = editor.view(WIDTH);
        assert_eq!((view.cursor_row, view.cursor_col), (1, 5));
    }

    #[test]
    fn a_full_row_leaves_the_cursor_inside_the_terminal() {
        let mut editor = Editor::default();
        type_text(&mut editor, "abcdefghij");

        let view = editor.view(WIDTH);

        assert!(
            view.cursor_col < WIDTH,
            "cursor at column {}",
            view.cursor_col
        );
    }

    #[test]
    fn backspace_and_delete_remove_whole_graphemes() {
        let mut editor = Editor::default();
        type_text(&mut editor, "ae\u{301}b");
        press(&mut editor, KeyCode::Left);
        press(&mut editor, KeyCode::Backspace);

        assert_eq!(rows(&editor), [" ab"]);
        press(&mut editor, KeyCode::Delete);
        assert_eq!(rows(&editor), [" a"]);
    }

    #[test]
    fn ctrl_w_deletes_a_word_and_a_line_is_deleted_by_the_key_the_user_gives_it() {
        let keymap = Keymap::parse(
            "[input]\ndelete_to_line_start = \"ctrl+u\"\n",
            std::path::Path::new("keybinds.toml"),
        )
        .unwrap();
        let mut editor = Editor::default();
        type_text(&mut editor, "one two three");
        editor.on_key(
            with(KeyModifiers::CONTROL, KeyCode::Char('w')),
            WIDTH,
            &keymap,
        );
        assert_eq!(rows(&editor), [" one two"]);

        editor.on_key(
            with(KeyModifiers::CONTROL, KeyCode::Char('u')),
            WIDTH,
            &keymap,
        );
        assert_eq!(rows(&editor), [" "]);
    }

    #[test]
    fn home_end_and_word_jumps_move_the_cursor() {
        let mut editor = Editor::default();
        type_text(&mut editor, "one two");
        press(&mut editor, KeyCode::Home);
        assert_eq!(editor.view(WIDTH).cursor_col, 1);

        editor.on_key(
            with(KeyModifiers::CONTROL, KeyCode::Right),
            WIDTH,
            &Keymap::default(),
        );
        assert_eq!(editor.view(WIDTH).cursor_col, 4);

        press(&mut editor, KeyCode::End);
        editor.on_key(
            with(KeyModifiers::ALT, KeyCode::Left),
            WIDTH,
            &Keymap::default(),
        );
        assert_eq!(editor.view(WIDTH).cursor_col, 5);
    }

    #[test]
    fn up_and_down_keep_their_column_across_a_short_row() {
        let mut editor = Editor::default();
        type_text(&mut editor, "abcdef\n\nabcdef");
        press(&mut editor, KeyCode::End);
        press(&mut editor, KeyCode::Up);
        assert_eq!(editor.view(WIDTH).cursor_col, 1);

        press(&mut editor, KeyCode::Up);
        assert_eq!(editor.view(WIDTH).cursor_col, 7);
    }

    #[test]
    fn recalling_walks_the_history_and_restores_the_draft() {
        let mut editor = Editor::with_history(["first".to_owned(), "second".to_owned()]);
        type_text(&mut editor, "draft");

        assert!(editor.recall_older_from_top(WIDTH));
        assert_eq!(rows(&editor), [" second"]);
        assert!(editor.recall_older_from_top(WIDTH));
        assert_eq!(rows(&editor), [" first"]);
        assert!(editor.recall_older_from_top(WIDTH));
        assert_eq!(rows(&editor), [" first"]);

        assert!(editor.recall_newer_from_bottom(WIDTH));
        assert_eq!(rows(&editor), [" second"]);
        assert!(editor.recall_newer_from_bottom(WIDTH));
        assert_eq!(rows(&editor), [" draft"]);
    }

    #[test]
    fn recalling_is_only_from_the_top_row_up_and_the_bottom_row_down() {
        let mut editor = Editor::with_history(["old".to_owned()]);
        type_text(&mut editor, "one\ntwo");

        assert!(!editor.recall_older_from_top(WIDTH));
        assert_eq!(rows(&editor), [" one", " two"]);
        press(&mut editor, KeyCode::Up);
        assert!(!editor.recall_newer_from_bottom(WIDTH));
        assert!(editor.recall_older_from_top(WIDTH));
        assert_eq!(rows(&editor), [" old"]);
    }

    #[test]
    fn up_and_down_only_move_the_cursor_once_recalling_is_not_theirs() {
        let mut editor = Editor::with_history(["old".to_owned()]);
        type_text(&mut editor, "draft");

        press(&mut editor, KeyCode::Up);
        press(&mut editor, KeyCode::Down);

        assert_eq!(rows(&editor), [" draft"]);
    }

    #[test]
    fn alt_backspace_deletes_a_word_and_ctrl_e_and_ctrl_enter_do_nothing() {
        let mut editor = Editor::default();
        type_text(&mut editor, "one two");
        editor.on_key(
            with(KeyModifiers::ALT, KeyCode::Backspace),
            WIDTH,
            &Keymap::default(),
        );
        assert_eq!(rows(&editor), [" one"]);

        press(&mut editor, KeyCode::Home);
        for key in [
            with(KeyModifiers::CONTROL, KeyCode::Char('e')),
            with(KeyModifiers::CONTROL, KeyCode::Enter),
        ] {
            assert_eq!(
                submitted(editor.on_key(key, WIDTH, &Keymap::default())),
                None
            );
        }
        assert_eq!(rows(&editor), [" one"]);
        assert_eq!(editor.view(WIDTH).cursor_col, 1);
    }

    #[test]
    fn a_submitted_message_joins_the_history_once() {
        let mut editor = Editor::default();
        for _ in 0..2 {
            type_text(&mut editor, "again");
            press(&mut editor, KeyCode::Enter);
        }

        editor.recall_older_from_top(WIDTH);
        editor.recall_older_from_top(WIDTH);

        assert_eq!(rows(&editor), [" again"]);
    }

    #[test]
    fn a_paste_keeps_its_lines_and_loses_its_control_characters() {
        let mut editor = Editor::default();

        editor.paste("one\r\ntwo\x1b[31m\tx");

        let rows: Vec<String> = editor.view(30).rows.iter().map(Line::text).collect();
        assert_eq!(rows, [" one", " two[31m    x"]);
    }

    #[test]
    fn a_large_paste_is_compact_in_the_editor_and_whole_on_submit() {
        let mut editor = Editor::default();
        let pasted = (1..=11)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");

        editor.paste(&pasted);

        assert_eq!(editor.text(), "[paste #1 +11 lines]");
        assert_eq!(press(&mut editor, KeyCode::Enter), Some(pasted));
    }

    #[test]
    fn a_tall_editor_scrolls_to_keep_the_cursor_in_view() {
        let mut editor = Editor::default();
        type_text(&mut editor, &"x\n".repeat(20));

        let view = editor.view(WIDTH);

        assert_eq!(view.rows.len(), MAX_ROWS);
        assert_eq!(view.cursor_row, MAX_ROWS - 1);
    }

    #[test]
    fn control_keys_without_a_binding_type_nothing() {
        let mut editor = Editor::default();

        editor.on_key(
            with(KeyModifiers::CONTROL, KeyCode::Char('x')),
            WIDTH,
            &Keymap::default(),
        );
        editor.on_key(
            with(KeyModifiers::ALT, KeyCode::Char('x')),
            WIDTH,
            &Keymap::default(),
        );

        assert_eq!(rows(&editor), [" "]);
    }

    #[test]
    fn a_tab_in_replaced_text_is_kept_and_takes_columns_without_corrupting_the_view() {
        let mut editor = Editor::default();

        editor.replace("a\tb");
        let view = editor.view(WIDTH);

        assert_eq!(editor.text(), "a\tb");
        assert_eq!(rows(&editor), [" a    b"]);
        assert_eq!(view.cursor_col, PAD + 1 + TAB_COLUMNS + 1);
    }
}
