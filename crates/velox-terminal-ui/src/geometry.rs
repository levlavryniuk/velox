//! Sizes and places on the terminal, which the renderers and what they draw share.

use crate::style::Line;

/// The terminal's size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Columns.
    pub width: u16,
    /// Rows.
    pub height: u16,
}

/// Where the text cursor sits: a row and a column within whatever is being drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) row: usize,
    pub(crate) col: usize,
}

/// The bottom of the screen: rows already fitted to the terminal's width, and the cursor if the
/// user is typing.
pub(crate) struct Live {
    pub(crate) rows: Vec<Line>,
    pub(crate) cursor: Option<Cursor>,
}
