//! Selecting text of the conversation with the mouse: a drag, a double click for a word and a
//! triple click for a row.
//!
//! The terminal's own selection is gone with its scrollback while velox scrolls the
//! conversation itself, so this is the one there is. It is anchored to rows of the
//! conversation, not of the screen, and stays on its text as the viewport scrolls.

use std::ops::Range;
use std::time::{Duration, Instant};

use crate::cells::{restyled, text_in, word_at};
use crate::style::{Ink, Line};
use crate::transcript::Document;

/// A cell of the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Point {
    pub(crate) row: usize,
    pub(crate) col: usize,
}

impl Point {
    /// The cell after this one, on its row.
    fn next(self) -> Self {
        Self {
            col: self.col + 1,
            ..self
        }
    }
}

/// How much a selection grows by when it is dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grain {
    Cell,
    Word,
    Row,
}

/// A selection: the unit it began with, the unit the pointer is on now, and everything between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    grain: Grain,
    began: Range<Point>,
    reaches: Range<Point>,
}

impl Selection {
    /// What a press at `at` selects, which `clicks` presses in a row make a cell, a word or a
    /// row of.
    pub(crate) fn begin(at: Point, clicks: u8, document: &Document<'_>) -> Self {
        let grain = match clicks {
            0 | 1 => Grain::Cell,
            2 => Grain::Word,
            _ => Grain::Row,
        };
        let unit = unit_at(grain, at, document);
        Self {
            grain,
            began: unit.clone(),
            reaches: unit,
        }
    }

    /// The pointer is dragged to `at`.
    pub(crate) fn drag_to(&mut self, at: Point, document: &Document<'_>) {
        self.reaches = unit_at(self.grain, at, document);
    }

    /// Whether nothing was dragged over: a press and a release on the same cell, which is a
    /// click, not a selection.
    pub(crate) fn is_a_click(&self) -> bool {
        self.grain == Grain::Cell && self.began == self.reaches
    }

    fn span(&self) -> Range<Point> {
        let start = self.began.start.min(self.reaches.start);
        let end = self.began.end.max(self.reaches.end);
        start..end
    }

    /// `line`, which is row `row` of the conversation, with what is selected of it marked.
    pub(crate) fn mark(&self, row: usize, line: &Line) -> Line {
        let span = self.span();
        if row < span.start.row || row > span.end.row {
            return line.clone();
        }
        // A Thumbnail's colour names its image, so reversing it would draw another one.
        restyled(line, &columns_of(&span, row, line), |style| {
            if matches!(style.ink, Ink::Thumbnail { .. }) {
                style
            } else {
                style.reverse()
            }
        })
    }

    /// What is selected, as text, a row to a line; a row that says what it copies as gives that,
    /// and a copy button gives nothing.
    pub(crate) fn text(&self, document: &Document<'_>) -> String {
        let span = self.span();
        (span.start.row..=span.end.row)
            .filter_map(|row| {
                let line = document.row(row).cloned().unwrap_or_default();
                if line.copy_button.is_some() {
                    return None;
                }
                match line.copied {
                    Some(copied) => (!copied.is_empty()).then_some(copied),
                    None => Some(text_in(&line, &columns_of(&span, row, &line))),
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The columns of row `row`, which is `line`, that `span` covers.
fn columns_of(span: &Range<Point>, row: usize, line: &Line) -> Range<usize> {
    let start = if row == span.start.row {
        span.start.col
    } else {
        0
    };
    let end = if row == span.end.row {
        span.end.col
    } else {
        line.width()
    };
    start..end
}

/// The unit of `grain` that holds `at`, which is a cell, the word it is in or its row.
fn unit_at(grain: Grain, at: Point, document: &Document<'_>) -> Range<Point> {
    let line = document.row(at.row).cloned().unwrap_or_default();
    let cols = match grain {
        Grain::Cell => None,
        Grain::Word => word_at(&line, at.col),
        Grain::Row => Some(0..line.width().max(1)),
    }
    .unwrap_or(at.col..at.col + 1);
    let start = Point {
        col: cols.start,
        ..at
    };
    start..Point {
        col: cols.end,
        ..at
    }
    .max(start.next())
}

/// How long after a press another one still counts towards a double or a triple click.
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// Counts presses that follow each other closely on the same cell.
#[derive(Debug, Default)]
pub(crate) struct Clicks {
    last: Option<(Instant, Point)>,
    count: u8,
}

impl Clicks {
    /// A press at `at` at `now`, and how many presses in a row it is: 1, 2 or 3, and then 1
    /// again.
    pub(crate) fn press(&mut self, at: Point, now: Instant) -> u8 {
        let repeated = self
            .last
            .is_some_and(|(then, there)| there == at && now.duration_since(then) <= MULTI_CLICK);
        self.count = if repeated { self.count % 3 + 1 } else { 1 };
        self.last = Some((now, at));
        self.count
    }
}

#[cfg(test)]
mod tests {
    use crate::graphics::Graphics;
    use crate::transcript::Transcript;

    use super::*;

    fn at(row: usize, col: usize) -> Point {
        Point { row, col }
    }

    fn conversation(rows: &[&str]) -> Transcript {
        let mut transcript = Transcript::default();
        transcript.push(rows.iter().map(|row| Line::plain(row)));
        transcript.fit(40, &mut Graphics::default());
        transcript
    }

    #[test]
    fn dragging_selects_from_the_cell_pressed_to_the_cell_released_on_inclusive() {
        let transcript = conversation(&["hello world", "second row"]);
        let document = transcript.document(Vec::new());
        let mut selection = Selection::begin(at(0, 6), 1, &document);

        selection.drag_to(at(1, 5), &document);

        assert_eq!(selection.text(&document), "world\nsecond");
    }

    #[test]
    fn dragging_backwards_selects_the_same_text() {
        let transcript = conversation(&["hello world"]);
        let document = transcript.document(Vec::new());
        let mut selection = Selection::begin(at(0, 4), 1, &document);

        selection.drag_to(at(0, 0), &document);

        assert_eq!(selection.text(&document), "hello");
    }

    #[test]
    fn a_press_and_a_release_on_one_cell_is_a_click_and_selects_nothing_to_keep() {
        let transcript = conversation(&["hello"]);
        let document = transcript.document(Vec::new());
        let mut selection = Selection::begin(at(0, 1), 1, &document);

        selection.drag_to(at(0, 1), &document);

        assert!(selection.is_a_click());
    }

    #[test]
    fn a_double_click_selects_the_word_and_dragging_grows_it_by_words() {
        let transcript = conversation(&["one two three"]);
        let document = transcript.document(Vec::new());
        let mut selection = Selection::begin(at(0, 5), 2, &document);
        assert_eq!(selection.text(&document), "two");
        assert!(!selection.is_a_click());

        selection.drag_to(at(0, 9), &document);

        assert_eq!(selection.text(&document), "two three");
    }

    #[test]
    fn a_triple_click_selects_the_row() {
        let transcript = conversation(&["one two", "three"]);
        let document = transcript.document(Vec::new());

        let selection = Selection::begin(at(0, 2), 3, &document);

        assert_eq!(selection.text(&document), "one two");
    }

    #[test]
    fn the_padding_of_a_row_is_not_copied() {
        let mut transcript = Transcript::default();
        transcript.push([Line::plain("card").on_surface()]);
        transcript.fit(12, &mut Graphics::default());
        let document = transcript.document(Vec::new());

        let selection = Selection::begin(at(0, 0), 3, &document);

        assert_eq!(selection.text(&document), "card");
    }

    #[test]
    fn marking_reverses_only_the_selected_cells_of_a_row() {
        let transcript = conversation(&["hello world"]);
        let document = transcript.document(Vec::new());
        let selection = Selection::begin(at(0, 6), 2, &document);

        let marked = selection.mark(0, &Line::plain("hello world"));

        let reversed: Vec<_> = marked
            .spans
            .iter()
            .filter(|span| span.style.modifiers != 0)
            .map(|span| span.text.as_str())
            .collect();
        assert_eq!(reversed, ["world"]);
        assert_eq!(
            selection.mark(1, &Line::plain("other")),
            Line::plain("other")
        );
    }

    #[test]
    fn presses_close_together_on_one_cell_count_up_and_then_start_over() {
        let mut clicks = Clicks::default();
        let start = Instant::now();
        let soon = |millis| start + Duration::from_millis(millis);

        assert_eq!(clicks.press(at(1, 1), start), 1);
        assert_eq!(clicks.press(at(1, 1), soon(100)), 2);
        assert_eq!(clicks.press(at(1, 1), soon(200)), 3);
        assert_eq!(clicks.press(at(1, 1), soon(300)), 1);
    }

    #[test]
    fn a_slow_press_or_one_somewhere_else_starts_a_new_count() {
        let mut clicks = Clicks::default();
        let start = Instant::now();
        clicks.press(at(1, 1), start);

        assert_eq!(clicks.press(at(1, 2), start + Duration::from_millis(10)), 1);
        assert_eq!(clicks.press(at(1, 2), start + Duration::from_secs(2)), 1);
    }
}
