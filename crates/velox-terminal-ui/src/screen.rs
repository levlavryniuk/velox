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

use crate::image::{self, Protocol};
use crate::style::Line;
use crate::theme::Theme;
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

/// How many committed lines are kept to replay after a width change. Older lines are dropped
/// from scrollback by the first width change after they fall out.
const KEPT_LINES: usize = 10_000;

/// Draws finished lines and the live area to `out`.
pub(crate) struct Screen<W> {
    out: W,
    size: Size,
    drawn: Drawn,
    /// The width changed, so the screen and scrollback are wiped and redrawn on the next
    /// [`present`](Self::present).
    stale: bool,
    /// Every line written into scrollback, kept so a width change can replay the conversation
    /// wrapped at the new width.
    committed: std::collections::VecDeque<Line>,
    image_protocol: Protocol,
    theme: Theme,
}

impl<W: Write> Screen<W> {
    pub(crate) fn new(out: W, size: Size, theme: Theme) -> Self {
        Self {
            out,
            size,
            drawn: Drawn::default(),
            stale: false,
            committed: std::collections::VecDeque::new(),
            image_protocol: Protocol::detect(),
            theme,
        }
    }

    /// The theme lines are coloured by.
    pub(crate) fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Colours what is drawn from now on by `theme`. What is already on the terminal stays as it
    /// was drawn until [`replay`](Self::replay)ed.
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

    /// Takes a new terminal size. A new width has the terminal re-wrap what it holds and move
    /// the cursor, so the next [`present`](Self::present) wipes the screen and scrollback and
    /// replays the conversation at the new width.
    pub(crate) fn resize(&mut self, size: Size) {
        self.stale |= size.width != self.size.width;
        self.size = size;
    }

    /// Forgets what was committed, so that the next [`present`](Self::present) wipes the screen
    /// and scrollback and draws only what is committed from then on: the conversation on show
    /// is being replaced.
    pub(crate) fn wipe(&mut self) {
        self.committed.clear();
        self.stale = true;
    }

    /// The terminal was given to another program, which drew on it and may have resized it as it
    /// pleased, and is back with the size it has now. Nothing on it can be trusted, the cursor's
    /// place included, so the next [`present`](Self::present) wipes the screen and scrollback and
    /// replays the conversation.
    pub(crate) fn replay(&mut self, size: Size) {
        self.size = size;
        self.stale = true;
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
        let mut shown_rows = Vec::new();
        let mut shown_cursor = live.cursor;
        for (index, line) in live.rows.iter().enumerate() {
            if let Some(cursor) = shown_cursor
                && cursor.row == index
            {
                shown_cursor = Some(Cursor {
                    row: shown_rows.len(),
                    col: cursor.col,
                });
            }
            shown_rows.extend(self.render(std::slice::from_ref(line)));
        }
        let shown = Live {
            rows: shown_rows,
            cursor: shown_cursor,
        };
        let (rows, cursor) = self.fit(&shown);

        let frame = if std::mem::take(&mut self.stale) {
            self.full_redraw(&rows, cursor)
        } else {
            // New commits go above the live area, erasing it as they pass, so the live area is
            // drawn from scratch; without them only the rows that changed are rewritten.
            let fresh = !commit.is_empty();
            let committed = self.wrap_rows(commit, width);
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

    /// The terminal after a width change: screen and scrollback wiped, then every committed
    /// line and the live area drawn again, wrapped at the new width.
    ///
    /// Scrollback has to go too. Rows the terminal's re-wrap pushed off the screen are already
    /// in it, and tmux (`scroll-on-clear`, on by default) moves the whole screen into it on a
    /// clear, so anything redrawn on top would show twice.
    fn full_redraw(&self, rows: &[String], cursor: Option<Cursor>) -> Frame {
        let committed = self.wrap_rows(&self.committed, usize::from(self.size.width));

        let mut frame = Frame::fresh();
        frame.begin();
        frame.wipe();
        frame.commit(&committed);
        frame.draw(&[], rows);
        frame.place(cursor);
        frame
    }

    /// Erases the live area and leaves the cursor where it began, for the shell to continue.
    pub(crate) fn clear_live(&mut self) -> io::Result<()> {
        self.erase_live()?;
        self.committed.clear();
        Ok(())
    }

    /// Erases the live area, leaving what was committed. The next [`present`](Self::present)
    /// draws the live area afresh where the cursor is, so the terminal can be given to another
    /// program meanwhile.
    pub(crate) fn erase_live(&mut self) -> io::Result<()> {
        let mut frame = Frame::over(&self.drawn);
        frame.begin();
        frame.rewind();
        frame.commit(&[]);
        frame.end(true);
        self.write(&frame)?;
        self.drawn = Drawn::default();
        Ok(())
    }

    fn render(&self, lines: &[Line]) -> Vec<Line> {
        let width = usize::from(self.size.width);
        lines
            .iter()
            .flat_map(|line| match &line.image {
                Some(image) => image::render(image, line, width, self.image_protocol, &self.theme),
                None => vec![line.clone()],
            })
            .collect()
    }

    fn wrap_rows<'a>(
        &self,
        lines: impl IntoIterator<Item = &'a Line>,
        width: usize,
    ) -> Vec<String> {
        self.render(&lines.into_iter().cloned().collect::<Vec<_>>())
            .iter()
            .flat_map(|line| wrap(line, width))
            .map(|line| line.to_ansi(&self.theme))
            .collect()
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
            .map(|line| fit_row(line, width, &self.theme))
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
fn fit_row(line: &Line, width: usize, theme: &Theme) -> String {
    if line.width() <= width {
        line.to_ansi(theme)
    } else {
        wrap(line, width)
            .first()
            .map(|row| row.to_ansi(theme))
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

    /// Erases the screen and then scrollback, with the cursor at the top left. In that order:
    /// a terminal that saves the screen into scrollback as it clears it has it wiped as well.
    fn wipe(&mut self) {
        self.buf.push_str("\x1b[H\x1b[2J\x1b[3J");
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

    /// A theme that leaves plain text to the terminal, so that only styled text is styled.
    fn plain_text() -> Theme {
        Theme::truecolour("text = \"default\"")
    }

    fn screen(size: Size) -> (Screen<Emulator>, Emulator) {
        let emulator = Emulator::new(size.height, size.width);
        (Screen::new(emulator.clone(), size, plain_text()), emulator)
    }

    /// A 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xff, 0xff, 0x3f, 0x00, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81, 0x84, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn a_committed_image_is_sent_to_the_terminal_once_as_graphics_over_blank_rows() {
        let mut screen = Screen::new(Vec::new(), SIZE, plain_text());
        screen.image_protocol = Protocol::Kitty;
        let image = Line::image(velox_protocol::Image { data: PNG.to_vec() });

        screen.present(&[image], &live(&["editor"])).unwrap();

        let written = String::from_utf8(screen.out.clone()).unwrap();
        assert_eq!(written.matches("\x1b_Ga=T,f=100,q=2,C=1,c=").count(), 1);
        assert!(written.contains("\x1b\\"), "the graphics command is closed");
    }

    #[test]
    fn without_graphics_an_image_is_committed_as_its_placeholder() {
        let mut screen = Screen::new(Vec::new(), SIZE, plain_text());
        screen.image_protocol = Protocol::None;
        let image = Line::image(velox_protocol::Image { data: PNG.to_vec() });

        screen.present(&[image], &live(&["editor"])).unwrap();

        let written = String::from_utf8(screen.out.clone()).unwrap();
        assert!(written.contains("[image png 1×1]"), "{written:?}");
        assert!(!written.contains("\x1b_G"));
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
    fn width_changes_while_streaming_leave_each_line_in_scrollback_once() {
        // tmux saves the screen into scrollback on every clear: each resize used to leave a
        // copy of the conversation there.
        let size = Size {
            width: 30,
            height: 8,
        };
        let terminal = Emulator::scrolling_on_clear(size.height, size.width);
        terminal.feed("$ velox\r\n");
        let mut screen = Screen::new(terminal.clone(), size, plain_text());
        let working = live(&["working", "editor", "footer"]);
        screen.present(&[], &working).unwrap();

        let lines: Vec<String> = (1..=12)
            .map(|n| format!("line {n} of the answer"))
            .collect();
        for (chunk, width) in lines.chunks(3).zip([18, 30, 12, 24]) {
            let chunk: Vec<Line> = chunk.iter().map(|line| Line::plain(line)).collect();
            screen.present(&chunk, &working).unwrap();
            terminal.resize(size.height, width);
            screen.resize(Size { width, ..size });
            screen.present(&[], &working).unwrap();
        }

        let transcript = terminal.transcript();
        for line in ["line 1 ", "line 12 ", "working", "footer"] {
            assert_eq!(
                transcript.matches(line).count(),
                1,
                "{line:?} in\n{transcript}"
            );
        }
        assert!(!transcript.contains("$ velox"), "{transcript}");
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
        Width(u16),
    }

    /// A size tall enough that steps without a width change never scroll the screen: scrolling
    /// is what a terminal does with history, and a scrolled screen is rightly not equal to a
    /// fresh one. A width change replays everything, so it is equal either way.
    const TALL: Size = Size {
        width: 20,
        height: 30,
    };

    fn text() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec("[a-z ]{0,12}", 0..3)
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![text().prop_map(Step::Commit), text().prop_map(Step::Live)]
    }

    fn step_or_resize() -> impl Strategy<Value = Step> {
        prop_oneof![3 => step(), 1 => (8..40u16).prop_map(Step::Width)]
    }

    fn lines(texts: &[String]) -> Vec<Line> {
        texts.iter().map(|text| Line::plain(text)).collect()
    }

    fn live_of(rows: &[String]) -> Live {
        Live {
            rows: lines(rows),
            cursor: None,
        }
    }

    /// Plays `steps` on a screen drawing to `terminal`, presenting after each one, and returns
    /// every line committed, the last live area and the last size.
    fn play(steps: Vec<Step>, size: Size, terminal: &Emulator) -> (Vec<String>, Vec<String>, Size) {
        let mut screen = Screen::new(terminal.clone(), size, plain_text());
        let mut committed = Vec::new();
        let mut last = Vec::new();
        for step in steps {
            let commit = match step {
                Step::Commit(commit) => commit,
                Step::Live(rows) => {
                    last = rows;
                    Vec::new()
                }
                Step::Width(width) => {
                    terminal.resize(size.height, width);
                    screen.resize(Size { width, ..size });
                    Vec::new()
                }
            };
            screen.present(&lines(&commit), &live_of(&last)).unwrap();
            committed.extend(commit);
        }
        (committed, last, screen.size())
    }

    /// What a terminal of `size` shows after `committed` and then `live` are drawn at once.
    fn drawn_at_once(committed: &[String], live: &[String], size: Size) -> String {
        let (mut screen, terminal) = screen(size);
        screen.present(&lines(committed), &live_of(live)).unwrap();
        terminal.transcript()
    }

    proptest! {
        #[test]
        fn a_diffed_redraw_looks_like_a_full_redraw(steps in prop::collection::vec(step(), 1..8)) {
            let terminal = Emulator::new(TALL.height, TALL.width);

            let (committed, last, size) = play(steps, TALL, &terminal);

            prop_assert_eq!(terminal.transcript(), drawn_at_once(&committed, &last, size));
        }

        #[test]
        fn after_width_changes_scrollback_holds_the_conversation_once(
            steps in prop::collection::vec(step_or_resize(), 1..12)
        ) {
            let terminal = Emulator::scrolling_on_clear(TALL.height, TALL.width);

            let (committed, last, size) = play(steps, TALL, &terminal);

            prop_assert_eq!(terminal.transcript(), drawn_at_once(&committed, &last, size));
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
