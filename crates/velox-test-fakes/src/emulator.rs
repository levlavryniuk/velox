//! A virtual terminal for testing Front-ends that draw: bytes in, screen and scrollback out.

use std::cell::RefCell;
use std::io;
use std::num::NonZeroU16;
use std::rc::Rc;

/// How many rows of scrollback the emulator keeps.
const SCROLLBACK_ROWS: usize = 10_000;

/// A terminal emulator a Front-end can draw to as an [`io::Write`].
///
/// Clones share one terminal, so a test hands a clone to the Front-end and reads the result
/// from its own.
#[derive(Clone)]
pub struct Emulator {
    state: Rc<RefCell<State>>,
}

struct State {
    parser: vt100::Parser,
    bytes_written: usize,
}

fn non_zero(n: u16) -> NonZeroU16 {
    NonZeroU16::MIN.max(NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN))
}

impl Emulator {
    /// A blank terminal of `rows` by `cols`.
    #[must_use]
    pub fn new(rows: u16, cols: u16) -> Self {
        let parser = vt100::Parser::new(non_zero(rows), non_zero(cols), SCROLLBACK_ROWS);
        Self {
            state: Rc::new(RefCell::new(State {
                parser,
                bytes_written: 0,
            })),
        }
    }

    /// Shows `text` as if a program had printed it, such as a shell prompt.
    pub fn feed(&self, text: &str) {
        self.state.borrow_mut().parser.process(text.as_bytes());
    }

    /// Resizes the terminal; what it holds is kept as is, not re-wrapped.
    pub fn resize(&self, rows: u16, cols: u16) {
        self.state
            .borrow_mut()
            .parser
            .set_size(non_zero(rows), non_zero(cols));
    }

    /// How many bytes were written to the terminal.
    #[must_use]
    pub fn bytes_written(&self) -> usize {
        self.state.borrow().bytes_written
    }

    /// The visible screen as text, one line per row, without trailing blank rows.
    #[must_use]
    pub fn screen_text(&self) -> String {
        join(self.screen_rows())
    }

    /// The rows that scrolled off the top, oldest first.
    #[must_use]
    pub fn scrollback_text(&self) -> String {
        let mut state = self.state.borrow_mut();
        let screen = state.parser.screen_mut();
        let cols = screen.size().1.get();
        screen.set_scrollback(usize::MAX);
        let total = screen.scrollback();
        let mut rows = Vec::new();
        for offset in (1..=total).rev() {
            screen.set_scrollback(offset);
            rows.extend(screen.rows(0, cols).next().map(|row| trimmed(&row)));
        }
        screen.set_scrollback(0);
        rows.join("\n")
    }

    /// Everything the user could scroll through: the scrollback, then the screen.
    #[must_use]
    pub fn transcript(&self) -> String {
        let scrollback = self.scrollback_text();
        let screen = self.screen_text();
        if scrollback.is_empty() {
            screen
        } else {
            format!("{scrollback}\n{screen}")
        }
    }

    /// The cursor's row and column on the screen.
    #[must_use]
    pub fn cursor(&self) -> (u16, u16) {
        self.state.borrow().parser.screen().cursor_position()
    }

    /// Whether the cursor is shown.
    #[must_use]
    pub fn cursor_visible(&self) -> bool {
        !self.state.borrow().parser.screen().hide_cursor()
    }

    /// Whether the cell at `row`, `col` of the screen has a colour or a text attribute.
    #[must_use]
    pub fn is_styled(&self, row: u16, col: u16) -> bool {
        self.state
            .borrow()
            .parser
            .screen()
            .cell(row, col)
            .is_some_and(|cell| {
                cell.fgcolor() != vt100::Color::Default
                    || cell.bold()
                    || cell.italic()
                    || cell.underline()
                    || cell.dim()
            })
    }

    fn screen_rows(&self) -> Vec<String> {
        let state = self.state.borrow();
        let screen = state.parser.screen();
        let cols = screen.size().1.get();
        screen.rows(0, cols).map(|row| trimmed(&row)).collect()
    }
}

impl io::Write for Emulator {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.state.borrow_mut();
        state.parser.process(bytes);
        state.bytes_written += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn trimmed(row: &str) -> String {
    row.trim_end().to_owned()
}

/// `rows` joined by newlines, with the blank ones at the end dropped.
fn join(mut rows: Vec<String>) -> String {
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    rows.join("\n")
}
