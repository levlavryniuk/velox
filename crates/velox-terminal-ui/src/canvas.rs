//! The renderer of the TUI, which owns the whole screen (ADR 0004).
//!
//! A frame is every row of the screen. Each is compared with the row the terminal shows, and
//! only those that changed are written, each at its own place. Every update is one write inside
//! synchronized output, so the terminal never shows half of it. Nothing here depends on where
//! anything was drawn before except those rows, so a new size or a terminal that another
//! program drew on is [`resize`](Canvas::resize)d and drawn again from blank. The images a frame
//! shows go out before its rows, and are sent again whenever it is drawn from blank; a sixel
//! strip is part of its row instead.

use std::fmt::Write as _;
use std::io::{self, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::geometry::{Live, Size};
use crate::graphics::Graphics;
use crate::inline::fit_row;
use crate::style::Line;
use crate::theme::Theme;
use crate::wrap::wrap;

/// Draws frames to `out`.
pub(crate) struct Canvas<W> {
    out: W,
    size: Size,
    theme: Theme,
    /// The rows the terminal shows, as written.
    drawn: Vec<String>,
    /// Nothing of what is drawn can be trusted, so the next frame is drawn from blank.
    stale: bool,
    graphics: Graphics,
}

impl<W: Write> Canvas<W> {
    pub(crate) fn new(out: W, size: Size, theme: Theme, graphics: Graphics) -> Self {
        Self {
            out,
            size,
            theme,
            drawn: Vec::new(),
            stale: true,
            graphics,
        }
    }

    /// How images are drawn.
    pub(crate) fn graphics(&mut self) -> &mut Graphics {
        &mut self.graphics
    }

    /// Frees every image the terminal was sent: the conversation that showed them is gone.
    pub(crate) fn delete_images(&mut self) -> io::Result<()> {
        let deletes = self.graphics.deletes();
        self.write_raw(deletes.as_bytes())
    }

    /// The theme lines are coloured by.
    pub(crate) fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Colours what is drawn from now on by `theme`, which is every row that changes colour with
    /// the next frame.
    pub(crate) fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Where drawing goes, for what is not drawing: a question to the terminal.
    pub(crate) fn out(&mut self) -> &mut W {
        &mut self.out
    }

    /// Writes `bytes` to the terminal as they are: control sequences that do not draw.
    pub(crate) fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.out.flush()
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }

    /// Takes a new size, which the next frame is drawn from blank for. So is the size a terminal
    /// is back with after another program had it, which drew on it and may have resized it.
    pub(crate) fn resize(&mut self, size: Size) {
        self.size = size;
        self.forget();
    }

    /// Forgets what the terminal shows, which another program had and drew on: the next frame
    /// is drawn from blank, and sends its images again.
    pub(crate) fn forget(&mut self) {
        self.stale = true;
        self.graphics.forget_sent();
    }

    /// Draws `frame`, whose rows are the screen's from the top, and puts the cursor where it
    /// says, or hides it.
    pub(crate) fn present(&mut self, frame: &Live) -> io::Result<()> {
        let (width, height) = (usize::from(self.size.width), usize::from(self.size.height));
        let mut shown: Vec<Line> = frame.rows.iter().take(height).cloned().collect();
        let images = self.graphics.draw(&mut shown);
        let mut rows: Vec<String> = (0..height)
            .map(|row| {
                shown
                    .get(row)
                    .map_or_else(String::new, |line| fit_row(line, width, &self.theme))
            })
            .collect();
        // Part of its row, so that it is written again when the row is, and only then.
        for (index, over) in &images.over {
            if let Some(row) = rows.get_mut(*index) {
                row.push_str(over);
            }
        }
        let mut update = String::from("\x1b[?2026h\x1b[?25l");
        if std::mem::take(&mut self.stale) {
            update.push_str("\x1b[2J");
            self.drawn.clear();
        }
        // After the screen is cleared, which may take images with it, and before the rows that
        // draw them.
        update.push_str(&images.before);
        for (index, row) in rows.iter().enumerate() {
            if self.drawn.get(index) != Some(row) {
                write!(update, "\x1b[{};1H\x1b[2K{row}", index + 1).ok();
            }
        }
        if let Some(cursor) = frame.cursor {
            let column = cursor.col.min(width.saturating_sub(1));
            write!(update, "\x1b[{};{}H\x1b[?25h", cursor.row + 1, column + 1).ok();
        }
        update.push_str("\x1b[?2026l");
        self.write_raw(update.as_bytes())?;
        self.drawn = rows;
        Ok(())
    }

    /// Writes `lines` below where the cursor is, wrapped to the width of the screen, one after
    /// the other: what is left in the shell when the TUI is gone. A copy button is left out,
    /// since no click reaches it there.
    pub(crate) fn print(&mut self, lines: &[Line]) -> io::Result<()> {
        let width = usize::from(self.size.width);
        let mut text = String::new();
        let shown = lines.iter().filter(|line| line.copy_button.is_none());
        for row in shown.flat_map(|line| wrap(line, width)) {
            text.push_str(&row.to_ansi(&self.theme));
            text.push_str("\r\n");
        }
        self.write_raw(text.as_bytes())
    }

    /// Asks the terminal to put `text` on the user's clipboard, as OSC 52 does. A terminal that
    /// does not take it ignores it, and nothing says it did.
    pub(crate) fn copy(&mut self, text: &str) -> io::Result<()> {
        let sequence = format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
        self.write_raw(sequence.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use velox_test_fakes::Emulator;

    use super::*;
    use crate::geometry::Cursor;

    const SIZE: Size = Size {
        width: 12,
        height: 4,
    };

    fn plain_text() -> Theme {
        Theme::truecolour("text = \"default\"")
    }

    fn canvas() -> (Canvas<Emulator>, Emulator) {
        let emulator = Emulator::new(SIZE.height, SIZE.width);
        (
            Canvas::new(emulator.clone(), SIZE, plain_text(), Graphics::default()),
            emulator,
        )
    }

    fn frame(rows: &[&str]) -> Live {
        Live {
            rows: rows.iter().map(|row| Line::plain(row)).collect(),
            cursor: None,
        }
    }

    #[test]
    fn every_row_is_drawn_at_its_own_place_and_what_was_there_is_gone() {
        let (mut canvas, terminal) = canvas();
        terminal.feed("$ ls\r\nfile\r\n");

        canvas.present(&frame(&["one", "two", "", "four"])).unwrap();

        assert_eq!(terminal.screen_text(), "one\ntwo\n\nfour");
    }

    #[test]
    fn only_the_rows_that_changed_are_written() {
        let (mut canvas, terminal) = canvas();
        canvas
            .present(&frame(&["one", "two", "three", "four"]))
            .unwrap();
        let before = terminal.bytes_written();

        canvas
            .present(&frame(&["one", "TWO", "three", "four"]))
            .unwrap();

        let written = terminal.written();
        let update = written.get(before..).unwrap_or_default();
        assert!(update.contains("TWO") && !update.contains("one") && !update.contains("four"));
        assert_eq!(terminal.screen_text(), "one\nTWO\nthree\nfour");
    }

    #[test]
    fn an_unchanged_frame_writes_no_text() {
        let (mut canvas, terminal) = canvas();
        canvas.present(&frame(&["one", "two"])).unwrap();
        let before = terminal.bytes_written();

        canvas.present(&frame(&["one", "two"])).unwrap();

        let update = terminal.bytes_written() - before;
        assert!(update < 30, "an unchanged frame wrote {update} bytes");
    }

    #[test]
    fn a_new_size_draws_the_screen_from_blank() {
        let (mut canvas, terminal) = canvas();
        canvas.present(&frame(&["one", "two"])).unwrap();

        terminal.resize(2, 6);
        canvas.resize(Size {
            width: 6,
            height: 2,
        });
        canvas.present(&frame(&["one", "two"])).unwrap();

        assert_eq!(terminal.screen_text(), "one\ntwo");
    }

    #[test]
    fn the_cursor_is_where_the_frame_puts_it_and_hidden_when_it_puts_it_nowhere() {
        let (mut canvas, terminal) = canvas();
        let mut typing = frame(&["> hi", "", "", "footer"]);
        typing.cursor = Some(Cursor { row: 0, col: 4 });

        canvas.present(&typing).unwrap();
        assert_eq!(terminal.cursor(), (0, 4));
        assert!(terminal.cursor_visible());

        canvas.present(&frame(&["> hi"])).unwrap();
        assert!(!terminal.cursor_visible());
    }

    #[test]
    fn a_row_wider_than_the_screen_is_cut() {
        let (mut canvas, terminal) = canvas();

        canvas.present(&frame(&["abcdefghijklmnop"])).unwrap();

        assert_eq!(terminal.screen_text(), "abcdefghijkl");
    }

    #[test]
    fn what_is_printed_wraps_to_the_screen_and_lands_below_the_cursor() {
        let (mut canvas, terminal) = canvas();
        terminal.feed("$ velox\r\n");

        canvas
            .print(&[Line::plain("hello there friend"), Line::plain("bye")])
            .unwrap();

        assert_eq!(terminal.transcript(), "$ velox\nhello there\nfriend\nbye");
    }

    #[test]
    fn a_copy_is_the_text_in_base64_for_the_clipboard() {
        let (mut canvas, terminal) = canvas();

        canvas.copy("hi").unwrap();

        assert_eq!(terminal.written(), "\x1b]52;c;aGk=\x07");
    }
}
