//! The line renderer, ADR 0002's main-screen design.
//!
//! Finished lines are written once, above the live area, and become the terminal's own
//! scrollback. Only the live area at the bottom is redrawn, and only the rows that changed.
//! Every update is one write inside synchronized output, so the terminal never shows half of it.
//!
//! The cursor is tracked as a row *within* the live area, and every move is relative to it:
//! nothing here knows where on the screen the live area sits, so it works wherever the shell
//! left the cursor and survives the terminal scrolling under it.

use std::io::{self, Write};

use crate::style::Line;
use crate::wrap::wrap;

/// The terminal's size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Columns.
    pub width: u16,
    /// Rows.
    pub height: u16,
}

/// Where the text cursor sits in the live area.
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

/// What the terminal shows of the live area.
#[derive(Default)]
struct Drawn {
    rows: Vec<String>,
    /// The row the terminal's cursor is on.
    cursor_row: usize,
}

/// How many committed lines are kept for a re-render after a width change. Only the rows a
/// screen can show are ever redrawn, so this is far more than enough.
const KEPT_LINES: usize = 10_000;

/// Draws finished lines and the live area to `out`.
pub(crate) struct Screen<W> {
    out: W,
    size: Size,
    drawn: Drawn,
    /// The width changed, so the screen is cleared and redrawn on the next
    /// [`present`](Self::present).
    stale: bool,
    /// Every line written into scrollback, kept so a width change can re-render the tail of
    /// the conversation wrapped at the new width.
    committed: std::collections::VecDeque<Line>,
}

impl<W: Write> Screen<W> {
    pub(crate) fn new(out: W, size: Size) -> Self {
        Self {
            out,
            size,
            drawn: Drawn::default(),
            stale: false,
            committed: std::collections::VecDeque::new(),
        }
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }

    /// Takes a new terminal size. A new width has the terminal re-wrap everything on screen and
    /// move the cursor, so the next [`present`](Self::present) clears the screen and redraws
    /// the committed tail at the new width; scrollback keeps everything that scrolled away.
    pub(crate) fn resize(&mut self, size: Size) {
        self.stale |= size.width != self.size.width;
        self.size = size;
    }

    /// Writes `commit` into scrollback, then brings the live area up to date with `live`.
    pub(crate) fn present(&mut self, commit: &[Line], live: &Live) -> io::Result<()> {
        let width = usize::from(self.size.width);
        for line in commit {
            self.committed.push_back(line.clone());
        }
        while self.committed.len() > KEPT_LINES {
            self.committed.pop_front();
        }
        let (rows, cursor) = self.fit(live);

        let frame = if std::mem::take(&mut self.stale) {
            self.full_redraw(&rows, cursor)
        } else {
            // New commits go above the live area, erasing it as they pass, so the live area is
            // drawn from scratch; without them only the rows that changed are rewritten.
            let fresh = !commit.is_empty();
            let committed: Vec<String> = commit
                .iter()
                .flat_map(|line| wrap(line, width))
                .map(|row| row.to_ansi())
                .collect();
            let mut frame = Frame::over(&self.drawn);
            frame.begin();
            if fresh {
                frame.rewind();
                frame.commit(&committed);
                frame.draw(&[], &rows);
            } else {
                frame.draw(self.drawn.rows.as_slice(), &rows);
            }
            frame.place(cursor);
            frame
        };
        let cursor_row = frame.row;
        self.write(&frame)?;

        self.drawn = Drawn { rows, cursor_row };
        Ok(())
    }

    /// The screen after a width change: cleared, the newest committed rows that still fit
    /// written above the live area, both wrapped at the new width.
    fn full_redraw(&self, rows: &[String], cursor: Option<Cursor>) -> Frame {
        let height = usize::from(self.size.height).max(1);
        let budget = height.saturating_sub(rows.len());
        let mut tail: Vec<String> = Vec::new();
        for line in self.committed.iter().rev() {
            let wrapped = wrap(line, usize::from(self.size.width));
            if tail.len() + wrapped.len() > budget {
                break;
            }
            tail.extend(wrapped.iter().rev().map(super::style::Line::to_ansi));
        }
        tail.reverse();

        let mut frame = Frame::fresh();
        frame.begin();
        frame.clear_screen();
        frame.commit(&tail);
        frame.draw(&[], rows);
        frame.place(cursor);
        frame
    }

    /// Erases the live area and leaves the cursor where it began, for the shell to continue.
    pub(crate) fn clear_live(&mut self) -> io::Result<()> {
        let mut frame = Frame::over(&self.drawn);
        frame.begin();
        frame.rewind();
        frame.commit(&[]);
        frame.end(true);
        self.write(&frame)?;
        self.drawn = Drawn::default();
        self.committed.clear();
        Ok(())
    }

    fn write(&mut self, frame: &Frame) -> io::Result<()> {
        self.out.write_all(frame.buf.as_bytes())?;
        self.out.flush()
    }

    /// The rows to draw, as text no wider than the terminal and no taller than it, and the
    /// cursor within them.
    fn fit(&self, live: &Live) -> (Vec<String>, Option<Cursor>) {
        let width = usize::from(self.size.width);
        let height = usize::from(self.size.height).max(1);
        let hidden = live.rows.len().saturating_sub(height);
        let rows = live
            .rows
            .iter()
            .skip(hidden)
            .map(|line| fit_row(line, width))
            .collect();
        let cursor = live.cursor.and_then(|cursor| {
            let row = cursor.row.checked_sub(hidden)?;
            Some(Cursor {
                row,
                col: cursor.col.min(width.saturating_sub(1)),
            })
        });
        (rows, cursor)
    }
}

/// `line` as terminal text of at most `width` columns, cut if it is wider.
fn fit_row(line: &Line, width: usize) -> String {
    if line.width() <= width {
        line.to_ansi()
    } else {
        wrap(line, width)
            .first()
            .map(Line::to_ansi)
            .unwrap_or_default()
    }
}

/// The bytes of one update, and where the cursor is as they are written.
struct Frame {
    buf: String,
    /// The live-area row the cursor is on.
    row: usize,
    /// How many rows of the live area exist; rows past it are made by line feeds.
    height: usize,
}

impl Frame {
    /// A frame that starts from a blank screen: the cursor is at the top left.
    fn fresh() -> Self {
        Self {
            buf: String::new(),
            row: 0,
            height: 1,
        }
    }

    /// A frame that starts with the cursor where `drawn` left it.
    fn over(drawn: &Drawn) -> Self {
        Self {
            buf: String::new(),
            row: drawn.cursor_row,
            height: drawn.rows.len().max(1),
        }
    }

    /// Starts synchronized output and hides the cursor, so nothing shows half-drawn.
    fn begin(&mut self) {
        self.buf.push_str("\x1b[?2026h\x1b[?25l");
    }

    /// Ends synchronized output, showing the cursor if the user is typing.
    fn end(&mut self, cursor_visible: bool) {
        if cursor_visible {
            self.buf.push_str("\x1b[?25h");
        }
        self.buf.push_str("\x1b[?2026l");
    }

    /// Erases the whole screen, leaving scrollback alone, with the cursor at the top left.
    fn clear_screen(&mut self) {
        self.buf.push_str("\x1b[H\x1b[2J");
        self.row = 0;
        self.height = 1;
    }

    /// Moves to the top of the live area and erases it and everything below.
    fn rewind(&mut self) {
        self.goto(0);
        self.buf.push_str("\r\x1b[J");
    }

    /// Writes finished rows from the top of the (erased) live area, then starts the new live
    /// area below them.
    fn commit(&mut self, rows: &[String]) {
        for row in rows {
            self.buf.push_str(row);
            self.buf.push_str("\r\n");
        }
        self.row = 0;
        self.height = 1;
    }

    /// Rewrites the rows of `prior` that differ from `rows`, and erases the ones left over.
    fn draw(&mut self, prior: &[String], rows: &[String]) {
        for (index, row) in rows.iter().enumerate() {
            if prior.get(index) != Some(row) {
                self.goto(index);
                self.buf.push_str("\r\x1b[2K");
                self.buf.push_str(row);
            }
        }
        if rows.len() < prior.len() {
            self.goto(rows.len());
            self.buf.push_str("\r\x1b[J");
        }
    }

    /// Puts the cursor in the live area, or leaves it hidden.
    fn place(&mut self, cursor: Option<Cursor>) {
        if let Some(cursor) = cursor {
            self.goto(cursor.row);
            self.csi(cursor.col + 1, 'G');
        }
        self.end(cursor.is_some());
    }

    /// Moves the cursor to `target`, making rows below the last one if there must be some.
    fn goto(&mut self, target: usize) {
        let last = self.height - 1;
        if target < self.row {
            self.csi(self.row - target, 'A');
        } else if target <= last {
            self.csi(target - self.row, 'B');
        } else {
            self.csi(last.saturating_sub(self.row), 'B');
            for _ in last.max(self.row)..target {
                self.buf.push_str("\r\n");
            }
            self.height = target + 1;
        }
        self.row = target;
    }

    /// A cursor movement; moving by none writes nothing.
    fn csi(&mut self, count: usize, command: char) {
        if count > 0 {
            self.buf.push_str("\x1b[");
            self.buf.push_str(&count.to_string());
            self.buf.push(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use velox_test_fakes::Emulator;

    use super::*;
    use crate::style::{Role, Span, Style};

    const SIZE: Size = Size {
        width: 20,
        height: 6,
    };

    fn live(rows: &[&str]) -> Live {
        Live {
            rows: rows.iter().map(|row| Line::plain(row)).collect(),
            cursor: None,
        }
    }

    fn screen(size: Size) -> (Screen<Emulator>, Emulator) {
        let emulator = Emulator::new(size.height, size.width);
        (Screen::new(emulator.clone(), size), emulator)
    }

    #[test]
    fn the_live_area_is_drawn_below_what_the_shell_left() {
        let (mut screen, terminal) = screen(SIZE);
        terminal.feed("$ ls\r\nfile\r\n");

        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        assert_eq!(terminal.transcript(), "$ ls\nfile\neditor\nfooter");
    }

    #[test]
    fn committed_lines_land_above_the_live_area_and_scroll_away() {
        let (mut screen, terminal) = screen(SIZE);
        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        let lines: Vec<Line> = (1..=8).map(|n| Line::plain(&format!("line {n}"))).collect();
        screen
            .present(&lines, &live(&["editor", "footer"]))
            .unwrap();

        assert_eq!(
            terminal.screen_text(),
            "line 5\nline 6\nline 7\nline 8\neditor\nfooter"
        );
        assert_eq!(terminal.scrollback_text(), "line 1\nline 2\nline 3\nline 4");
    }

    #[test]
    fn a_live_area_that_grows_and_shrinks_leaves_no_trace() {
        let (mut screen, terminal) = screen(SIZE);
        screen
            .present(&[], &live(&["tail", "editor", "footer"]))
            .unwrap();

        screen.present(&[], &live(&["editor", "footer"])).unwrap();
        assert_eq!(terminal.transcript(), "editor\nfooter");

        screen
            .present(&[], &live(&["a", "b", "editor", "footer"]))
            .unwrap();
        assert_eq!(terminal.transcript(), "a\nb\neditor\nfooter");
    }

    #[test]
    fn an_unchanged_live_area_writes_no_text() {
        let (mut screen, terminal) = screen(SIZE);
        screen.present(&[], &live(&["editor", "footer"])).unwrap();
        let before = terminal.bytes_written();

        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        let update = terminal.bytes_written() - before;
        assert!(update < 40, "an unchanged frame wrote {update} bytes");
    }

    #[test]
    fn the_cursor_is_placed_in_the_editor() {
        let (mut screen, terminal) = screen(SIZE);
        let live = Live {
            rows: vec![Line::plain("> hello"), Line::plain("footer")],
            cursor: Some(Cursor { row: 0, col: 7 }),
        };

        screen.present(&[], &live).unwrap();

        assert_eq!(terminal.cursor(), (0, 7));
        assert!(terminal.cursor_visible());
    }

    #[test]
    fn styles_do_not_leak_between_rows() {
        let (mut screen, terminal) = screen(SIZE);
        let loud = Line::new(vec![Span::new("loud", Style::of(Role::Error))]);
        let live = Live {
            rows: vec![loud, Line::plain("calm")],
            cursor: None,
        };

        screen.present(&[], &live).unwrap();

        assert!(terminal.is_styled(0, 0));
        assert!(!terminal.is_styled(1, 0));
    }

    #[test]
    fn a_live_area_taller_than_the_terminal_shows_its_bottom() {
        let (mut screen, terminal) = screen(Size {
            width: 20,
            height: 3,
        });

        screen
            .present(&[], &live(&["1", "2", "3", "4", "5"]))
            .unwrap();

        assert_eq!(terminal.screen_text(), "3\n4\n5");
    }

    #[test]
    fn a_new_width_redraws_the_live_area() {
        let (mut screen, terminal) = screen(SIZE);
        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        terminal.resize(SIZE.height, 10);
        screen.resize(Size { width: 10, ..SIZE });
        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        assert_eq!(terminal.transcript(), "editor\nfooter");
    }

    #[test]
    fn a_width_change_while_streaming_redraws_without_duplicates() {
        let size = Size {
            width: 20,
            height: 10,
        };
        let (mut screen, terminal) = screen(size);
        screen.present(&[], &live(&["editor", "footer"])).unwrap();

        let long = "the quick brown fox jumps over the lazy dog";
        screen
            .present(&[Line::plain(long)], &live(&["tail", "editor", "footer"]))
            .unwrap();
        screen
            .present(
                &[Line::plain("second")],
                &live(&["tail", "editor", "footer"]),
            )
            .unwrap();

        terminal.resize(size.height, 12);
        screen.resize(Size { width: 12, ..size });
        screen
            .present(&[], &live(&["tail", "editor", "footer"]))
            .unwrap();

        let shown = terminal.screen_text();
        // The committed tail is on screen once, wrapped at the new width, with the live area
        // below it and nothing drawn twice.
        assert_eq!(
            shown.lines().filter(|row| row.contains("second")).count(),
            1,
            "{shown}"
        );
        assert_eq!(
            shown.lines().filter(|row| row.contains("tail")).count(),
            1,
            "{shown}"
        );
        assert!(shown.contains("the quick"), "{shown}");
        assert!(shown.contains("brown fox"), "{shown}");
        // What scrolled off is in scrollback exactly once.
        assert_eq!(
            terminal
                .scrollback_text()
                .lines()
                .filter(|row| row.contains("second"))
                .count(),
            0,
            "{}",
            terminal.scrollback_text()
        );
    }

    #[test]
    fn clearing_hands_the_screen_back_to_the_shell() {
        let (mut screen, terminal) = screen(SIZE);
        screen
            .present(&[Line::plain("done")], &live(&["editor", "footer"]))
            .unwrap();

        screen.clear_live().unwrap();

        assert_eq!(terminal.transcript(), "done");
        assert_eq!(terminal.cursor(), (1, 0));
        assert!(terminal.cursor_visible());
    }

    #[derive(Debug, Clone)]
    enum Step {
        Commit(Vec<String>),
        Live(Vec<String>),
    }

    /// A size tall enough that the steps below never scroll the screen: scrolling is what a
    /// terminal does with history, and a scrolled screen is rightly not equal to a fresh one.
    const TALL: Size = Size {
        width: 20,
        height: 30,
    };

    fn step() -> impl Strategy<Value = Step> {
        let text = prop::collection::vec("[a-z ]{0,12}", 0..3);
        prop_oneof![
            text.clone().prop_map(Step::Commit),
            text.prop_map(Step::Live)
        ]
    }

    proptest! {
        #[test]
        fn a_diffed_redraw_looks_like_a_full_redraw(steps in prop::collection::vec(step(), 1..8)) {
            let (mut incremental, terminal) = screen(TALL);
            let mut committed = Vec::new();
            let mut last = Vec::new();
            for step in steps {
                let (commit, rows) = match step {
                    Step::Commit(lines) => (lines, last.clone()),
                    Step::Live(rows) => (Vec::new(), rows),
                };
                let to_lines = |texts: &[String]| texts.iter().map(|t| Line::plain(t)).collect::<Vec<_>>();
                incremental.present(&to_lines(&commit), &Live { rows: to_lines(&rows), cursor: None }).unwrap();
                committed.extend(commit);
                last = rows;
            }

            let (mut fresh, expected) = screen(TALL);
            let to_lines = |texts: &[String]| texts.iter().map(|t| Line::plain(t)).collect::<Vec<_>>();
            fresh.present(&to_lines(&committed), &Live { rows: to_lines(&last), cursor: None }).unwrap();

            prop_assert_eq!(terminal.transcript(), expected.transcript());
        }

        #[test]
        fn no_row_is_wider_than_the_terminal(text in "[ a-z日本]{0,80}") {
            let (mut screen, terminal) = screen(SIZE);

            screen.present(&[Line::plain(&text)], &live(&[&text])).unwrap();

            for row in terminal.transcript().lines() {
                prop_assert!(unicode_width::UnicodeWidthStr::width(row) <= usize::from(SIZE.width));
            }
        }
    }
}
