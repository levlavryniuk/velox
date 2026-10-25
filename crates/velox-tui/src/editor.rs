//! The multi-line editor: text, a cursor, history, and the rows they draw as.
//!
//! The cursor is a byte offset that always sits on a grapheme boundary. Long lines wrap by
//! columns, not at words, so a cursor position maps to a screen position by arithmetic.

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::style::{Line, Span, Style, sanitize};

/// Blank columns left of the text.
const PAD: usize = 1;
/// The most rows the editor shows; beyond that it scrolls to keep the cursor in view.
const MAX_ROWS: usize = 8;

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

    /// Replaces what is being typed with `text`, the cursor at its end.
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

    pub(crate) fn clear(&mut self) {
        self.pastes.clear();
        self.text.clear();
        self.cursor = 0;
        self.edited();
    }

    /// Puts `text` before everything in the editor, set apart from it by a blank line. The
    /// cursor stays on the same character, or goes to the end of `text` when there is nothing
    /// else.
    pub(crate) fn prepend(&mut self, text: &str) {
        let separator = if self.text.is_empty() { "" } else { "\n\n" };
        let prefix = format!("{text}{separator}");
        self.text.insert_str(0, &prefix);
        self.cursor += prefix.len();
        self.edited();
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

    /// Whether `key` submits the text: Enter, unless it asks for a new line.
    pub(crate) fn submits(key: KeyEvent) -> bool {
        key.code == KeyCode::Enter
            && !key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
    }

    /// Applies `key`; returns the text when the key submits it.
    pub(crate) fn handle(&mut self, key: KeyEvent, width: usize) -> Option<String> {
        if Self::submits(key) {
            return self.submit();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Char(c) if !ctrl && !alt => self.insert(&sanitize(&c.to_string())),
            KeyCode::Backspace => self.delete(self.previous_boundary(), self.cursor),
            KeyCode::Delete => self.delete(self.cursor, self.next_boundary()),
            KeyCode::Char('w') if ctrl => self.delete(self.word_kill_start(), self.cursor),
            KeyCode::Char('u') if ctrl => self.delete(self.line_start(), self.cursor),
            KeyCode::Char('k') if ctrl => self.delete(self.cursor, self.line_end()),
            KeyCode::Left if ctrl || alt => self.move_to(self.word_start()),
            KeyCode::Right if ctrl || alt => self.move_to(self.word_end()),
            KeyCode::Char('b') if alt => self.move_to(self.word_start()),
            KeyCode::Char('f') if alt => self.move_to(self.word_end()),
            KeyCode::Left => self.move_to(self.previous_boundary()),
            KeyCode::Right => self.move_to(self.next_boundary()),
            KeyCode::Home => self.move_to(self.line_start()),
            KeyCode::End => self.move_to(self.line_end()),
            KeyCode::Char('a') if ctrl => self.move_to(self.line_start()),
            KeyCode::Char('e') if ctrl => self.move_to(self.line_end()),
            KeyCode::Up => self.up(text_width(width)),
            KeyCode::Down => self.down(text_width(width)),
            KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Insert
            | KeyCode::F(_)
            | KeyCode::Null
            | KeyCode::Esc
            | KeyCode::CapsLock
            | KeyCode::ScrollLock
            | KeyCode::NumLock
            | KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::Menu
            | KeyCode::KeypadBegin
            | KeyCode::Media(_)
            | KeyCode::Modifier(_)
            // A Char whose guard did not match, such as Ctrl+X.
            | KeyCode::Char(_) => {}
        }
        None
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
                    Span::new(text, Style::PLAIN),
                ])
            })
            .collect();
        View {
            rows: lines,
            cursor_row: cursor_row - top,
            cursor_col: cursor_col + PAD,
        }
    }

    fn submit(&mut self) -> Option<String> {
        let text = self.expanded_text().trim().to_owned();
        if text.is_empty() {
            return None;
        }
        self.clear();
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        Some(text)
    }

    fn expanded_text(&self) -> String {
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

    /// Where ctrl+w kills back to: the start of the word before the cursor, taking the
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
            .map_or(0, UnicodeWidthStr::width);
        (row, col)
    }

    fn up(&mut self, width: usize) {
        let rows = layout(&self.text, width);
        let (row, col) = self.position(&rows);
        match row.checked_sub(1) {
            Some(above) => self.move_vertically(&rows, above, col),
            None => self.recall_older(),
        }
    }

    fn down(&mut self, width: usize) {
        let rows = layout(&self.text, width);
        let (row, col) = self.position(&rows);
        if row + 1 < rows.len() {
            self.move_vertically(&rows, row + 1, col);
        } else {
            self.recall_newer();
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
            if used + grapheme.width() > goal {
                break;
            }
            used += grapheme.width();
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
            let columns = grapheme.width();
            if used > 0 && used + columns > width {
                rows.push(start..offset + index);
                start = offset + index;
                used = 0;
            }
            used += columns;
        }
        rows.push(start..offset + line.len());
        offset += line.len() + 1;
    }
    rows
}

#[cfg(test)]
mod tests {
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
                editor.handle(with(KeyModifiers::SHIFT, KeyCode::Enter), WIDTH);
            } else {
                editor.handle(key(KeyCode::Char(c)), WIDTH);
            }
        }
    }

    fn press(editor: &mut Editor, code: KeyCode) -> Option<String> {
        editor.handle(key(code), WIDTH)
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

        editor.prepend("restored");

        assert_eq!(rows(&editor), [" restored", " ", " typing"]);
        let view = editor.view(20);
        assert_eq!((view.cursor_row, view.cursor_col), (2, 1 + "typin".len()));
    }

    #[test]
    fn text_prepended_to_an_empty_editor_is_all_there_is() {
        let mut editor = Editor::default();

        editor.prepend("restored");

        assert_eq!(rows(&editor), [" restored"]);
        assert_eq!(editor.view(20).cursor_col, 1 + "restored".len());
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
        editor.handle(with(KeyModifiers::SHIFT, KeyCode::Enter), WIDTH);
        type_text(&mut editor, "b");
        editor.handle(with(KeyModifiers::ALT, KeyCode::Enter), WIDTH);
        type_text(&mut editor, "c");
        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Char('j')), WIDTH);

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
    fn ctrl_w_deletes_a_word_and_ctrl_u_a_line() {
        let mut editor = Editor::default();
        type_text(&mut editor, "one two three");
        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Char('w')), WIDTH);
        assert_eq!(rows(&editor), [" one two"]);

        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Char('u')), WIDTH);
        assert_eq!(rows(&editor), [" "]);
    }

    #[test]
    fn home_end_and_word_jumps_move_the_cursor() {
        let mut editor = Editor::default();
        type_text(&mut editor, "one two");
        press(&mut editor, KeyCode::Home);
        assert_eq!(editor.view(WIDTH).cursor_col, 1);

        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Right), WIDTH);
        assert_eq!(editor.view(WIDTH).cursor_col, 4);

        press(&mut editor, KeyCode::End);
        editor.handle(with(KeyModifiers::ALT, KeyCode::Left), WIDTH);
        assert_eq!(editor.view(WIDTH).cursor_col, 5);
    }

    #[test]
    fn up_and_down_keep_their_column_across_a_short_row() {
        let mut editor = Editor::default();
        type_text(&mut editor, "abcdef\n\nabcdef");
        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Char('e')), WIDTH);
        press(&mut editor, KeyCode::Up);
        assert_eq!(editor.view(WIDTH).cursor_col, 1);

        press(&mut editor, KeyCode::Up);
        assert_eq!(editor.view(WIDTH).cursor_col, 7);
    }

    #[test]
    fn up_and_down_walk_the_history_and_restore_the_draft() {
        let mut editor = Editor::with_history(["first".to_owned(), "second".to_owned()]);
        type_text(&mut editor, "draft");

        press(&mut editor, KeyCode::Up);
        assert_eq!(rows(&editor), [" second"]);
        press(&mut editor, KeyCode::Up);
        assert_eq!(rows(&editor), [" first"]);
        press(&mut editor, KeyCode::Up);
        assert_eq!(rows(&editor), [" first"]);

        press(&mut editor, KeyCode::Down);
        assert_eq!(rows(&editor), [" second"]);
        press(&mut editor, KeyCode::Down);
        assert_eq!(rows(&editor), [" draft"]);
    }

    #[test]
    fn a_submitted_message_joins_the_history_once() {
        let mut editor = Editor::default();
        for _ in 0..2 {
            type_text(&mut editor, "again");
            press(&mut editor, KeyCode::Enter);
        }

        press(&mut editor, KeyCode::Up);
        press(&mut editor, KeyCode::Up);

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

        editor.handle(with(KeyModifiers::CONTROL, KeyCode::Char('x')), WIDTH);
        editor.handle(with(KeyModifiers::ALT, KeyCode::Char('x')), WIDTH);

        assert_eq!(rows(&editor), [" "]);
    }
}
