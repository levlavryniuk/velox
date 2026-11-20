//! A line as the terminal's cells: cutting it, padding it and restyling it by column, which
//! is what a selection, a scrollbar and a button laid over a row need.
//!
//! A column is a cell of the terminal, so a wide character is two of them and is never split:
//! a cut or a range that would fall inside one leaves it out whole.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::style::{Line, Span, Style};

/// One grapheme of a line, with where it starts.
struct Cell<'a> {
    text: &'a str,
    style: Style,
    start: usize,
    width: usize,
}

impl Cell<'_> {
    fn end(&self) -> usize {
        self.start + self.width
    }
}

fn cells(line: &Line) -> Vec<Cell<'_>> {
    let mut start = 0;
    let mut cells = Vec::new();
    for span in &line.spans {
        for text in span.text.graphemes(true) {
            let width = text.width();
            cells.push(Cell {
                text,
                style: span.style,
                start,
                width,
            });
            start += width;
        }
    }
    cells
}

/// A line of the cells given, which share spans where their styles agree.
fn assembled<'a>(cells: impl IntoIterator<Item = (&'a str, Style)>, fill: bool) -> Line {
    let mut spans: Vec<Span> = Vec::new();
    for (text, style) in cells {
        match spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => spans.push(Span {
                text: text.to_owned(),
                style,
            }),
        }
    }
    let mut line = Line::new(spans);
    line.fill = fill;
    line
}

/// The first `columns` columns of `line`, padded with spaces up to them when it is shorter.
pub(crate) fn fitted(line: &Line, columns: usize) -> Line {
    let kept = cells(line)
        .into_iter()
        .take_while(|cell| cell.end() <= columns)
        .map(|cell| (cell.text, cell.style))
        .collect::<Vec<_>>();
    let mut fitted = assembled(kept, line.fill);
    let short = columns.saturating_sub(fitted.width());
    if short > 0 {
        fitted
            .spans
            .push(Span::new(&" ".repeat(short), Style::PLAIN));
    }
    fitted
}

/// `line` with the columns in `range` in the style `restyle` makes of theirs.
pub(crate) fn restyled(
    line: &Line,
    range: &Range<usize>,
    restyle: impl Fn(Style) -> Style,
) -> Line {
    let marked = cells(line).into_iter().map(|cell| {
        let inside = cell.start >= range.start && cell.end() <= range.end;
        let style = if inside {
            restyle(cell.style)
        } else {
            cell.style
        };
        (cell.text, style)
    });
    assembled(marked, line.fill)
}

/// The text in the columns of `range`, without the spaces a row is padded with at its end.
pub(crate) fn text_in(line: &Line, range: &Range<usize>) -> String {
    let text: String = cells(line)
        .into_iter()
        .filter(|cell| cell.start >= range.start && cell.end() <= range.end)
        .map(|cell| cell.text)
        .collect();
    text.trim_end().to_owned()
}

/// How the characters of a row group when a double click picks a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Other,
}

/// What joins words into one in a path or an identifier, as the terminals' own word selection
/// has it.
const JOINERS: &str = "/-+\\~_.";

impl Class {
    fn of(text: &str) -> Self {
        if text.chars().all(char::is_whitespace) {
            Self::Space
        } else if text
            .chars()
            .all(|c| c.is_alphanumeric() || JOINERS.contains(c))
        {
            Self::Word
        } else {
            Self::Other
        }
    }
}

/// The columns of the word, the run of blanks or the run of punctuation that column `at` is in;
/// `None` past the end of the text.
pub(crate) fn word_at(line: &Line, at: usize) -> Option<Range<usize>> {
    let cells = cells(line);
    let hit = cells
        .iter()
        .position(|cell| cell.start <= at && at < cell.end())?;
    let class = Class::of(cells.get(hit)?.text);
    let same = |cell: &&Cell<'_>| Class::of(cell.text) == class;
    let before = cells.get(..hit)?.iter().rev().take_while(same).count();
    let after = cells.get(hit..)?.iter().take_while(same).count();
    let first = cells.get(hit - before)?;
    let last = cells.get(hit + after - 1)?;
    Some(first.start..last.end())
}

#[cfg(test)]
mod tests {
    use velox_protocol::Role;

    use super::*;

    fn line(text: &str) -> Line {
        Line::plain(text)
    }

    #[test]
    fn a_cut_keeps_the_first_columns_and_pads_a_short_line() {
        assert_eq!(fitted(&line("hello"), 3).text(), "hel");
        assert_eq!(fitted(&line("hi"), 5).text(), "hi   ");
    }

    #[test]
    fn a_wide_character_that_does_not_fit_is_left_out_and_its_column_padded() {
        assert_eq!(fitted(&line("日本"), 3).text(), "日 ");
    }

    #[test]
    fn restyling_a_range_splits_the_spans_at_its_edges_and_keeps_the_text() {
        let line = Line::new(vec![
            Span::new("abc", Style::PLAIN),
            Span::new("def", Style::of(Role::Error)),
        ]);

        let marked = restyled(&line, &(2..4), Style::reverse);

        assert_eq!(marked.text(), "abcdef");
        let styles: Vec<_> = marked
            .spans
            .iter()
            .map(|span| (span.text.as_str(), span.style.modifiers != 0))
            .collect();
        assert_eq!(
            styles,
            [("ab", false), ("c", true), ("d", true), ("ef", false)]
        );
    }

    #[test]
    fn the_text_of_a_range_loses_the_padding_at_the_end_of_a_row() {
        assert_eq!(text_in(&line("hello   "), &(2..8)), "llo");
    }

    #[test]
    fn a_word_is_the_run_around_the_column_and_paths_hold_together() {
        let row = line("see src/lib.rs now");

        assert_eq!(word_at(&row, 5), Some(4..14));
        assert_eq!(word_at(&row, 0), Some(0..3));
        assert_eq!(word_at(&row, 3), Some(3..4), "a blank is a run of its own");
        assert_eq!(word_at(&row, 40), None);
    }

    #[test]
    fn punctuation_that_does_not_join_is_a_run_of_its_own() {
        assert_eq!(word_at(&line("a(b)"), 1), Some(1..2));
    }
}
