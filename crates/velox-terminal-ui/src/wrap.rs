//! Wrapping logical lines to the terminal's width.
//!
//! Lines break at spaces; a word wider than a row is split where it must be. Continuation rows
//! start with the line's `hang`, unless that would leave too little room for text.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::graphics::Graphics;
use crate::image;
use crate::style::{Figure, Line, Span, Style};
use crate::table::Table;

/// The narrowest width wrapping works with: room for one wide character.
pub(crate) const MIN_WIDTH: usize = 2;

/// One grapheme with the style of the span it came from.
struct Atom<'a> {
    text: &'a str,
    style: Style,
    width: usize,
}

impl Atom<'_> {
    fn is_space(&self) -> bool {
        self.text.chars().all(char::is_whitespace)
    }
}

/// The row being filled.
struct Row {
    spans: Vec<Span>,
    width: usize,
}

impl Row {
    fn new(prefix: &[Span]) -> Self {
        Self {
            width: prefix.iter().map(Span::width).sum(),
            spans: prefix.to_vec(),
        }
    }

    fn push(&mut self, atom: &Atom<'_>) {
        self.width += atom.width;
        match self.spans.last_mut() {
            Some(last) if last.style == atom.style => last.text.push_str(atom.text),
            _ => self.spans.push(Span {
                text: atom.text.to_owned(),
                style: atom.style,
            }),
        }
    }

    /// Drops the spaces a break leaves at the end of the row.
    fn trim_end(&mut self) {
        while let Some(last) = self.spans.last_mut() {
            let kept = last.text.trim_end().len();
            self.width -= last.text.get(kept..).map_or(0, UnicodeWidthStr::width);
            last.text.truncate(kept);
            if !last.text.is_empty() {
                break;
            }
            self.spans.pop();
        }
    }
}

/// `line` as rows no wider than `width`. A line that holds an image is wrapped as what stands
/// in for it, as every text view shows it, and one that holds a table is the table laid out to
/// fit.
pub(crate) fn wrap(line: &Line, width: usize) -> Vec<Line> {
    match &line.figure {
        Some(Figure::Image(picture)) => wrap(&image::placeholder(picture, line), width),
        Some(Figure::Table(table)) => wrap_table(table, line, width),
        None => wrap_text(line, width),
    }
}

/// `line` as [`wrap`] has it, but for the screen: an image is what `graphics` draws it as.
pub(crate) fn wrap_drawn(line: &Line, width: usize, graphics: &mut Graphics) -> Vec<Line> {
    match &line.figure {
        Some(Figure::Image(image)) => graphics.rows(image, line, width),
        Some(Figure::Table(_)) | None => wrap(line, width),
    }
}

/// `table` laid out in the room the line's spans leave, its first row after them and the rest
/// after the hang. A table that cannot narrow enough is broken across rows like any text.
fn wrap_table(table: &Table, line: &Line, width: usize) -> Vec<Line> {
    table
        .layout(width.saturating_sub(line.width()))
        .into_iter()
        .enumerate()
        .flat_map(|(index, row)| {
            let lead = if index == 0 { &line.spans } else { &line.hang };
            let mut row = row.prefixed(lead.clone(), Vec::new());
            row.fill = line.fill;
            wrap_text(&row, width)
        })
        .collect()
}

fn wrap_text(line: &Line, width: usize) -> Vec<Line> {
    let width = width.max(MIN_WIDTH);
    let hang: &[Span] = if line.hang.iter().map(Span::width).sum::<usize>() * 2 > width {
        &[]
    } else {
        &line.hang
    };
    let atoms = atoms(line);
    let mut wrapper = Wrapper {
        width,
        hang,
        done: Vec::new(),
        row: Row::new(&[]),
    };
    for run in runs(&atoms) {
        wrapper.place(run);
    }
    wrapper.finish(line)
}

/// Splits a line into graphemes, so a wide emoji or a combining mark is never cut.
fn atoms(line: &Line) -> Vec<Atom<'_>> {
    line.spans
        .iter()
        .flat_map(|span| {
            span.text.graphemes(true).map(|text| Atom {
                text,
                style: span.style,
                width: text.width(),
            })
        })
        .collect()
}

/// Consecutive atoms that are all spaces, or all not.
fn runs<'a, 'b>(atoms: &'b [Atom<'a>]) -> impl Iterator<Item = &'b [Atom<'a>]> {
    atoms.chunk_by(|a, b| a.is_space() == b.is_space())
}

struct Wrapper<'a> {
    width: usize,
    hang: &'a [Span],
    done: Vec<Row>,
    row: Row,
}

impl Wrapper<'_> {
    fn place(&mut self, run: &[Atom<'_>]) {
        let Some(first) = run.first() else { return };
        let run_width: usize = run.iter().map(|atom| atom.width).sum();
        if first.is_space() {
            self.place_spaces(run, run_width);
        } else {
            self.place_word(run, run_width);
        }
    }

    /// Leading spaces are indentation and stay; spaces that do not fit are the break.
    fn place_spaces(&mut self, run: &[Atom<'_>], run_width: usize) {
        let leading = self.done.is_empty() && self.row.spans.is_empty();
        if leading || self.row.width + run_width <= self.width {
            for atom in run {
                self.row.push(atom);
            }
        } else {
            self.break_row();
        }
    }

    fn place_word(&mut self, run: &[Atom<'_>], run_width: usize) {
        if self.row.width + run_width > self.width && self.has_text() {
            self.break_row();
        }
        for atom in run {
            if self.row.width + atom.width > self.width && self.has_text() {
                self.break_row();
            }
            self.row.push(atom);
        }
    }

    /// Whether the row holds anything but the hang prefix.
    fn has_text(&self) -> bool {
        let prefix = if self.done.is_empty() {
            0
        } else {
            self.hang.iter().map(Span::width).sum()
        };
        self.row.width > prefix
    }

    fn break_row(&mut self) {
        let mut row = std::mem::replace(&mut self.row, Row::new(self.hang));
        row.trim_end();
        self.done.push(row);
    }

    /// The rows of `line`, each padded with the surface to the full width when it fills, and
    /// each the copy button `line` is.
    fn finish(mut self, line: &Line) -> Vec<Line> {
        self.done.push(self.row);
        let width = self.width;
        self.done
            .into_iter()
            .map(|mut row| {
                if line.fill {
                    let padding = " ".repeat(width.saturating_sub(row.width));
                    row.spans
                        .push(Span::new(&padding, Style::PLAIN.on_surface()));
                }
                let mut wrapped = Line::new(row.spans);
                wrapped.fill = line.fill;
                wrapped.copy_button.clone_from(&line.copy_button);
                wrapped
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::style::Role;
    use crate::theme::Theme;

    fn texts(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::text).collect()
    }

    #[test]
    fn breaks_at_spaces() {
        let rows = wrap(&Line::plain("the quick brown fox"), 10);

        assert_eq!(texts(&rows), ["the quick", "brown fox"]);
    }

    #[test]
    fn splits_a_word_wider_than_the_row() {
        let rows = wrap(&Line::plain("abcdefghij"), 4);

        assert_eq!(texts(&rows), ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn keeps_leading_indentation() {
        let rows = wrap(&Line::plain("    code here"), 20);

        assert_eq!(texts(&rows), ["    code here"]);
    }

    #[test]
    fn continuation_rows_start_with_the_hang() {
        let line = Line::plain("• one two three").with_hang(vec![Span::new("  ", Style::PLAIN)]);

        assert_eq!(texts(&wrap(&line, 9)), ["• one two", "  three"]);
    }

    #[test]
    fn a_hang_wider_than_half_the_row_is_dropped() {
        let line = Line::plain("abcdefgh").with_hang(vec![Span::new("      ", Style::PLAIN)]);

        assert_eq!(texts(&wrap(&line, 8)), ["abcdefgh"]);
        assert_eq!(texts(&wrap(&line, 4)), ["abcd", "efgh"]);
    }

    #[test]
    fn styles_follow_their_text_across_a_break() {
        let line = Line::new(vec![
            Span::new("plain ", Style::PLAIN),
            Span::new("loud words", Style::of(Role::Error)),
        ]);

        let rows = wrap(&line, 12);
        let theme = Theme::truecolour("text = \"default\"\nerror = \"red\"");

        assert_eq!(texts(&rows), ["plain loud", "words"]);
        assert_eq!(
            rows.iter()
                .map(|row| row.to_ansi(&theme))
                .collect::<Vec<_>>(),
            ["plain \x1b[31mloud\x1b[0m", "\x1b[31mwords\x1b[0m"]
        );
    }

    #[test]
    fn a_wide_character_is_never_split() {
        let rows = wrap(&Line::plain("日本語"), 5);

        assert_eq!(texts(&rows), ["日本", "語"]);
    }

    fn without_whitespace(text: &str) -> String {
        text.split_whitespace().collect()
    }

    proptest! {
        #[test]
        fn no_row_is_wider_than_the_terminal(text in "[ a-zA-Z日本é\u{301}😀]{0,120}", width in 2usize..40) {
            let rows = wrap(&Line::plain(&text), width);

            for row in &rows {
                prop_assert!(row.width() <= width, "{row:?} is wider than {width}");
            }
        }

        #[test]
        fn wrapping_keeps_every_character(text in "[ a-zA-Z日本é😀]{0,120}", width in 2usize..40) {
            let rows = wrap(&Line::plain(&text), width);

            let kept: String = rows.iter().map(Line::text).collect();
            prop_assert_eq!(without_whitespace(&kept), without_whitespace(&text));
        }
    }
}
