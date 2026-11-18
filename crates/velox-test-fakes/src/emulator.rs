//! A virtual terminal for testing Front-ends that draw: bytes in, screen and scrollback out.

use std::cell::RefCell;
use std::io;
use std::num::NonZeroU16;
use std::rc::Rc;

/// How many rows of scrollback the emulator keeps.
const SCROLLBACK_ROWS: usize = 10_000;

/// A colour a terminal shows a cell in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// The terminal's own.
    Default,
    /// An entry of the 256-colour palette, which includes the 16 of the terminal's own.
    Indexed(u8),
    /// A true colour.
    Rgb(u8, u8, u8),
}

impl From<vt100::Color> for Paint {
    fn from(colour: vt100::Color) -> Self {
        match colour {
            vt100::Color::Default => Self::Default,
            vt100::Color::Idx(index) => Self::Indexed(index),
            vt100::Color::Rgb(red, green, blue) => Self::Rgb(red, green, blue),
        }
    }
}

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
    /// Every byte written, as the terminal received it.
    written: Vec<u8>,
    /// Whether erasing the whole screen first moves it into scrollback.
    scrolls_on_clear: bool,
}

/// Erase the whole screen.
const CLEAR_SCREEN: &[u8] = b"\x1b[2J";

fn non_zero(n: u16) -> NonZeroU16 {
    NonZeroU16::MIN.max(NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN))
}

impl Emulator {
    /// A blank terminal of `rows` by `cols`.
    #[must_use]
    pub fn new(rows: u16, cols: u16) -> Self {
        Self::with(rows, cols, false)
    }

    /// A blank terminal of `rows` by `cols` that, like tmux with `scroll-on-clear` (its
    /// default), moves the screen into scrollback before erasing all of it (`CSI 2J`). Only a
    /// `CSI 2J` inside a single write is seen.
    #[must_use]
    pub fn scrolling_on_clear(rows: u16, cols: u16) -> Self {
        Self::with(rows, cols, true)
    }

    fn with(rows: u16, cols: u16, scrolls_on_clear: bool) -> Self {
        let parser = vt100::Parser::new(non_zero(rows), non_zero(cols), SCROLLBACK_ROWS);
        Self {
            state: Rc::new(RefCell::new(State {
                parser,
                bytes_written: 0,
                written: Vec::new(),
                scrolls_on_clear,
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

    /// Everything written to the terminal, escape sequences included, as the terminal received
    /// it.
    #[must_use]
    pub fn written(&self) -> String {
        String::from_utf8_lossy(&self.state.borrow().written).into_owned()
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

    /// Whether the cell at `row`, `col` of the screen has a colour, a background or a text
    /// attribute.
    #[must_use]
    pub fn is_styled(&self, row: u16, col: u16) -> bool {
        self.state
            .borrow()
            .parser
            .screen()
            .cell(row, col)
            .is_some_and(|cell| {
                cell.fgcolor() != vt100::Color::Default
                    || cell.bgcolor() != vt100::Color::Default
                    || cell.bold()
                    || cell.italic()
                    || cell.underline()
                    || cell.dim()
            })
    }

    /// The foreground and the background of the cell at `row`, `col` of the screen; `None` when
    /// there is no such cell.
    #[must_use]
    pub fn colours(&self, row: u16, col: u16) -> Option<(Paint, Paint)> {
        let state = self.state.borrow();
        let cell = state.parser.screen().cell(row, col)?;
        Some((cell.fgcolor().into(), cell.bgcolor().into()))
    }

    /// The row and column of the first place `text` is on the screen, for asking about the
    /// colours there.
    #[must_use]
    pub fn find(&self, text: &str) -> Option<(u16, u16)> {
        self.screen_rows()
            .iter()
            .enumerate()
            .find_map(|(row, line)| {
                let column = line
                    .find(text)
                    .map(|byte| line.get(..byte).map_or(0, |before| before.chars().count()))?;
                Some((u16::try_from(row).ok()?, u16::try_from(column).ok()?))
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
        if state.scrolls_on_clear {
            state.process_scrolling_on_clear(bytes);
        } else {
            state.parser.process(bytes);
        }
        state.bytes_written += bytes.len();
        state.written.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl State {
    /// Processes `bytes`, scrolling the screen into scrollback before each `CSI 2J`.
    fn process_scrolling_on_clear(&mut self, mut bytes: &[u8]) {
        while let Some(at) = bytes
            .windows(CLEAR_SCREEN.len())
            .position(|window| window == CLEAR_SCREEN)
        {
            let (before, clear) = bytes.split_at(at);
            self.parser.process(before);
            self.scroll_screen_away();
            self.parser.process(CLEAR_SCREEN);
            bytes = clear.get(CLEAR_SCREEN.len()..).unwrap_or_default();
        }
        self.parser.process(bytes);
    }

    /// Moves every row of the screen into scrollback, leaving the cursor where it was.
    fn scroll_screen_away(&mut self) {
        let rows = self.parser.screen().size().0.get();
        let mut scroll = format!("\x1b7\x1b[{rows};1H");
        scroll.push_str(&"\n".repeat(usize::from(rows)));
        scroll.push_str("\x1b8");
        self.parser.process(scroll.as_bytes());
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
