//! Markdown tables, laid out when they are wrapped: only the width they are shown at says how
//! wide each column can be.
//!
//! Columns that fit are as wide as their widest cell. When the table is wider than the room,
//! the widest columns give way first, and their cells wrap inside them, so a long description
//! narrows while the short columns beside it keep their shape.

use unicode_width::UnicodeWidthStr;

use crate::style::{Line, Span, Style};
use crate::theme::Part;
use crate::wrap::{MIN_WIDTH, wrap};

/// Where a column's cells sit in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

/// The spans of one cell.
pub(crate) type Cell = Vec<Span>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    /// How each column aligns its cells; there are as many columns as entries.
    pub(crate) columns: Vec<Align>,
    pub(crate) header: Vec<Cell>,
    pub(crate) body: Vec<Vec<Cell>>,
}

/// The characters a horizontal rule starts, crosses each column border, and ends with.
struct Edge {
    left: char,
    cross: char,
    right: char,
}

const TOP: Edge = Edge {
    left: '┌',
    cross: '┬',
    right: '┐',
};
const MIDDLE: Edge = Edge {
    left: '├',
    cross: '┼',
    right: '┤',
};
const BOTTOM: Edge = Edge {
    left: '└',
    cross: '┴',
    right: '┘',
};

impl Table {
    /// The table drawn in a frame no wider than `width`, unless even its narrowest columns are
    /// wider. A rule sets the header apart, and the body rows too once one of them wraps, so
    /// the lines of one row are not mistaken for the next.
    pub(crate) fn layout(&self, width: usize) -> Vec<Line> {
        let widths = self.column_widths(width);
        let body: Vec<Vec<Line>> = self.body.iter().map(|row| self.row(row, &widths)).collect();
        let ruled = body.iter().any(|lines| lines.len() > 1);
        let mut lines = vec![rule(&widths, &TOP)];
        lines.extend(self.row(&self.header, &widths));
        for (index, row) in body.into_iter().enumerate() {
            if index == 0 || ruled {
                lines.push(rule(&widths, &MIDDLE));
            }
            lines.extend(row);
        }
        lines.push(rule(&widths, &BOTTOM));
        lines
    }

    /// How wide each column's text is, so that the frame fits `width`.
    fn column_widths(&self, width: usize) -> Vec<usize> {
        let needs: Vec<Need> = (0..self.columns.len())
            .map(|column| {
                std::iter::once(&self.header)
                    .chain(&self.body)
                    .filter_map(|row| row.get(column))
                    .map(|cell| Need::of(cell))
                    .fold(Need::EMPTY_COLUMN, Need::max)
            })
            .collect();
        // Each column has a space either side of its text, and a border after it; the first
        // has one before it too.
        let frame = 3 * needs.len() + 1;
        share(&needs, width.saturating_sub(frame))
    }

    /// The lines of one row: each cell wrapped to its column, and the shorter ones run on with
    /// blank lines.
    fn row(&self, cells: &[Cell], widths: &[usize]) -> Vec<Line> {
        let wrapped: Vec<Vec<Line>> = widths
            .iter()
            .enumerate()
            .map(|(column, &width)| {
                let cell = cells.get(column).cloned().unwrap_or_default();
                wrap(&Line::new(cell), width)
            })
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        (0..height)
            .map(|index| {
                let mut spans = vec![border("│ ")];
                let columns = wrapped.iter().zip(widths).zip(&self.columns);
                for (column, ((lines, &width), &align)) in columns.enumerate() {
                    if column > 0 {
                        spans.push(border(" │ "));
                    }
                    let line = lines.get(index).cloned().unwrap_or_default();
                    spans.extend(aligned(line, width, align));
                }
                spans.push(border(" │"));
                Line::new(spans)
            })
            .collect()
    }
}

/// How wide a column would like to be: wide enough for its widest cell on one line, and at
/// least wide enough for its longest word, which would otherwise be broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Need {
    whole: usize,
    word: usize,
}

impl Need {
    /// What a column of empty cells needs: room to show that it is there.
    const EMPTY_COLUMN: Self = Self { whole: 1, word: 1 };

    fn of(cell: &[Span]) -> Self {
        let text: String = cell.iter().map(|span| span.text.as_str()).collect();
        Self {
            whole: text.width(),
            word: text.split_whitespace().map(str::width).max().unwrap_or(0),
        }
    }

    fn max(self, other: Self) -> Self {
        Self {
            whole: self.whole.max(other.whole),
            word: self.word.max(other.word),
        }
    }
}

/// Column widths that add up to no more than `room`, if each column can have at least the
/// narrowest width a cell wraps to.
///
/// Every column is capped at one width, the widest that fits, so the columns that need less
/// keep what they need and the rest share what is left. A column never goes below its longest
/// word while the longest words of all of them fit.
fn share(needs: &[Need], room: usize) -> Vec<usize> {
    if needs.iter().map(|need| need.whole).sum::<usize>() <= room {
        return needs.iter().map(|need| need.whole).collect();
    }
    let words_fit = needs.iter().map(|need| need.word).sum::<usize>() <= room;
    let floor = |need: &Need| if words_fit { need.word } else { 0 };
    let capped = |cap: usize| -> Vec<usize> {
        needs
            .iter()
            .map(|need| need.whole.min(cap).max(floor(need)))
            .collect()
    };
    let fits = |cap: usize| capped(cap).iter().sum::<usize>() <= room;
    // The widest cap that fits; a cap of nothing always does, the floors alone fitting.
    let (mut cap, mut too_wide) = (0, needs.iter().map(|need| need.whole).max().unwrap_or(0));
    while too_wide - cap > 1 {
        let middle = cap + (too_wide - cap) / 2;
        if fits(middle) {
            cap = middle;
        } else {
            too_wide = middle;
        }
    }
    // The cap is a whole number; the room that leaves goes to the columns it narrowed, a cell
    // each.
    let mut widths = capped(cap);
    let mut spare = room.saturating_sub(widths.iter().sum());
    for (width, need) in widths.iter_mut().zip(needs) {
        if *width == cap && need.whole > cap && spare > 0 {
            *width += 1;
            spare -= 1;
        }
        *width = (*width).max(need.whole.min(MIN_WIDTH));
    }
    widths
}

/// `line` padded to `width` on the side `align` leaves open.
fn aligned(line: Line, width: usize, align: Align) -> Vec<Span> {
    let pad = width.saturating_sub(line.width());
    let (before, after) = match align {
        Align::Left => (0, pad),
        Align::Center => (pad / 2, pad - pad / 2),
        Align::Right => (pad, 0),
    };
    let mut spans = vec![Span::new(&" ".repeat(before), Style::PLAIN)];
    spans.extend(line.spans);
    spans.push(Span::new(&" ".repeat(after), Style::PLAIN));
    spans.retain(|span| !span.text.is_empty());
    spans
}

/// A horizontal rule across the columns.
fn rule(widths: &[usize], edge: &Edge) -> Line {
    let segments: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
    let text = format!(
        "{}{}{}",
        edge.left,
        segments.join(&edge.cross.to_string()),
        edge.right
    );
    Line::new(vec![border(&text)])
}

fn border(text: &str) -> Span {
    Span::new(text, Style::part(Part::Border))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cell(text: &str) -> Cell {
        vec![Span::new(text, Style::PLAIN)]
    }

    fn table(columns: Vec<Align>, header: &[&str], body: &[&[&str]]) -> Table {
        Table {
            columns,
            header: header.iter().map(|text| cell(text)).collect(),
            body: body
                .iter()
                .map(|row| row.iter().map(|text| cell(text)).collect())
                .collect(),
        }
    }

    fn drawn(table: &Table, width: usize) -> Vec<String> {
        table.layout(width).iter().map(Line::text).collect()
    }

    #[test]
    fn a_table_that_fits_is_framed_with_its_columns_as_wide_as_their_widest_cell() {
        let table = table(
            vec![Align::Left, Align::Left],
            &["Name", "Role"],
            &[&["ada", "engineer"], &["grace", "admiral"]],
        );

        assert_eq!(
            drawn(&table, 80),
            [
                "┌───────┬──────────┐",
                "│ Name  │ Role     │",
                "├───────┼──────────┤",
                "│ ada   │ engineer │",
                "│ grace │ admiral  │",
                "└───────┴──────────┘",
            ]
        );
    }

    #[test]
    fn cells_sit_where_their_column_aligns_them() {
        let table = table(
            vec![Align::Left, Align::Center, Align::Right],
            &["left", "center", "right"],
            &[&["a", "b", "c"]],
        );

        assert_eq!(drawn(&table, 80)[3], "│ a    │   b    │     c │");
    }

    #[test]
    fn a_table_too_wide_narrows_its_widest_column_and_wraps_its_cells_with_rules_between_rows() {
        let table = table(
            vec![Align::Left, Align::Left],
            &["Flag", "Meaning"],
            &[
                &["-v", "prints every step the agent takes"],
                &["-q", "quiet"],
            ],
        );

        assert_eq!(
            drawn(&table, 30),
            [
                "┌──────┬─────────────────────┐",
                "│ Flag │ Meaning             │",
                "├──────┼─────────────────────┤",
                "│ -v   │ prints every step   │",
                "│      │ the agent takes     │",
                "├──────┼─────────────────────┤",
                "│ -q   │ quiet               │",
                "└──────┴─────────────────────┘",
            ]
        );
    }

    #[test]
    fn a_table_with_no_body_yet_is_its_header_in_a_frame() {
        let table = table(vec![Align::Left], &["only"], &[]);

        assert_eq!(drawn(&table, 80), ["┌──────┐", "│ only │", "└──────┘"]);
    }

    /// Columns that would like to be `whole` wide, their longest word `word` wide.
    fn needs(columns: &[(usize, usize)]) -> Vec<Need> {
        columns
            .iter()
            .map(|&(whole, word)| Need { whole, word })
            .collect()
    }

    #[test]
    fn columns_that_fit_are_as_wide_as_they_would_like() {
        assert_eq!(share(&needs(&[(3, 3), (5, 2)]), 20), [3, 5]);
    }

    #[test]
    fn the_columns_share_the_room_the_short_ones_keeping_what_they_need() {
        assert_eq!(share(&needs(&[(4, 4), (50, 6), (30, 6)]), 40), [4, 18, 18]);
        assert_eq!(share(&needs(&[(4, 4), (50, 6), (31, 6)]), 41), [4, 19, 18]);
    }

    #[test]
    fn a_column_keeps_its_longest_word_whole_while_every_columns_longest_word_fits() {
        let path_and_prose = needs(&[(40, 40), (100, 10)]);

        assert_eq!(share(&path_and_prose, 60), [40, 20]);
        assert_eq!(share(&path_and_prose, 40), [20, 20]);
    }

    proptest! {
        #[test]
        fn a_table_never_draws_wider_than_its_room_while_its_columns_can_narrow_that_far(
            header in proptest::array::uniform3("[a-z]{1,12}( [a-z]{1,12}){0,6}"),
            body in proptest::collection::vec(
                proptest::array::uniform3("[a-z]{1,12}( [a-z]{1,12}){0,6}"),
                0..4,
            ),
            width in 16usize..100,
        ) {
            let row = |texts: &[String; 3]| texts.iter().map(|text| cell(text)).collect();
            let table = Table {
                columns: vec![Align::Left, Align::Center, Align::Right],
                header: row(&header),
                body: body.iter().map(row).collect(),
            };

            for line in table.layout(width) {
                prop_assert!(line.width() <= width, "{:?} is wider than {width}", line.text());
            }
        }
    }
}
