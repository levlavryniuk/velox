//! Rows taller than the room there is for them: the window onto them that keeps the cursor in
//! view, and the rows around it that say there is more above or below.

use std::ops::Range;

use crate::geometry::Cursor;
use crate::style::{Line, Role, Span, Style};

/// What the row above the window shows at its right while rows are left out above it.
pub(super) const UP: &str = "↑";
/// What the row under the window shows at its right while rows are left out below it.
pub(super) const DOWN: &str = "↓";

/// Rows that scroll, and what of them is to be in view.
pub(super) struct Scrolling {
    pub(super) rows: Vec<Line>,
    /// The rows to show as much of as fits, from the first: the rows of the row the cursor is on,
    /// and a preview stacked under the options.
    pub(super) focus: Range<usize>,
    /// Where the terminal's cursor goes among the rows. Its row is always in view.
    pub(super) cursor: Cursor,
}

/// The rows of a [`Scrolling`] that are in view.
pub(super) struct Window {
    pub(super) rows: Vec<Line>,
    /// Where the terminal's cursor goes among the rows in view.
    pub(super) cursor: Cursor,
    /// Whether rows are left out above the window.
    pub(super) above: bool,
    /// Whether rows are left out below the window.
    pub(super) below: bool,
}

impl Scrolling {
    /// The rows in view in `room` rows.
    pub(super) fn window(self, room: usize) -> Window {
        let total = self.rows.len();
        let first = first_shown(total, room, &self.focus, self.cursor.row);
        let last = total.min(first + room.max(1));
        Window {
            above: first > 0,
            below: last < total,
            cursor: Cursor {
                row: self.cursor.row - first,
                col: self.cursor.col,
            },
            rows: self.rows.into_iter().take(last).skip(first).collect(),
        }
    }
}

/// The first of `total` rows to show in `room` rows: the one that shows as much of `focus` as
/// fits, with the `cursor`'s row in view however little room there is.
fn first_shown(total: usize, room: usize, focus: &Range<usize>, cursor: usize) -> usize {
    let room = room.max(1);
    if total <= room {
        return 0;
    }
    focus
        .end
        .saturating_sub(room)
        .min(focus.start)
        .max((cursor + 1).saturating_sub(room))
        .min(cursor)
        .min(total - room)
}

/// The blank row between the rows that scroll and what stays put around them, with `arrow` at
/// its right when there is `more` that way, for a terminal `width` columns wide.
pub(super) fn edge(width: usize, more: bool, arrow: &str) -> Line {
    if !more {
        return Line::blank();
    }
    Line::new(vec![
        Span::new(&" ".repeat(width.saturating_sub(2)), Style::PLAIN),
        Span::new(arrow, Style::of(Role::Dim)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_that_fit_show_from_the_top() {
        assert_eq!(first_shown(5, 8, &(3..5), 4), 0);
    }

    #[test]
    fn the_window_moves_only_as_far_as_the_focus_needs() {
        // Rows 0-9, room for 4: a focus at the top stays put, one further down is brought up.
        assert_eq!(first_shown(10, 4, &(1..3), 1), 0);
        assert_eq!(first_shown(10, 4, &(5..7), 5), 3);
        assert_eq!(first_shown(10, 4, &(8..10), 8), 6);
    }

    #[test]
    fn a_focus_taller_than_the_room_shows_from_its_first_row() {
        // The option under the cursor at row 2, and a preview under the options down to row 12.
        assert_eq!(first_shown(13, 4, &(2..13), 2), 2);
    }

    #[test]
    fn the_cursors_row_is_in_view_even_far_down_a_tall_focus() {
        // Writing on the sixth row of a long answer that starts at row 1.
        assert_eq!(first_shown(10, 3, &(1..9), 6), 4);
    }

    #[test]
    fn rows_marked_as_left_out_are_the_ones_outside_the_window() {
        let rows = (0..6).map(|row| Line::plain(&row.to_string())).collect();
        let scrolling = Scrolling {
            rows,
            focus: 2..3,
            cursor: Cursor { row: 2, col: 5 },
        };

        let window = scrolling.window(2);

        let shown: Vec<String> = window.rows.iter().map(Line::text).collect();
        assert_eq!(shown, ["1", "2"]);
        assert!(window.above && window.below);
        assert_eq!((window.cursor.row, window.cursor.col), (1, 5));
    }
}
