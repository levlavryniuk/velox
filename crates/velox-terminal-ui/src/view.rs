//! What the user sees of the conversation and does to it: the viewport, the scrollbar, the
//! button back to the latest, the copy buttons and the mouse.
//!
//! A frame is the conversation in a viewport above a dock that stays where it is: the editor
//! or a question, with what belongs to it. The dock takes the rows it needs from the bottom of
//! the screen, and the conversation scrolls in the rest.

use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use crate::cells::fitted;
use crate::geometry::{Cursor, Live, Size};
use crate::scroll::{self, Scroll, Way};
use crate::selection::{Clicks, Point, Selection};
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::transcript::Document;

/// How many rows a notch of the mouse wheel scrolls.
const WHEEL_ROWS: usize = 3;

/// What is on the scrollbar where there is no thumb, and where there is.
const TRACK: &str = "│";
const THUMB: &str = "┃";

/// What the button back to the latest says.
const JUMP: &str = " ↓ Jump to latest ";

/// The screen to be drawn: the conversation, and the dock below it.
pub(crate) struct Layout<'a> {
    size: Size,
    document: Document<'a>,
    /// The dock's rows, cut to the screen if they are taller than it.
    dock: Live,
}

impl<'a> Layout<'a> {
    pub(crate) fn new(size: Size, document: Document<'a>, dock: Live) -> Self {
        let hidden = dock.rows.len().saturating_sub(usize::from(size.height));
        let cursor = dock.cursor.and_then(|cursor| {
            let row = cursor.row.checked_sub(hidden)?;
            Some(Cursor { row, ..cursor })
        });
        let rows = dock.rows.into_iter().skip(hidden).collect();
        Self {
            size,
            document,
            dock: Live { rows, cursor },
        }
    }

    fn width(&self) -> usize {
        usize::from(self.size.width)
    }

    /// How many rows the conversation has to be shown in.
    fn viewport(&self) -> usize {
        usize::from(self.size.height).saturating_sub(self.dock.rows.len())
    }
}

/// What a press of the left button went on to do, until it is released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    /// Selecting text.
    Selecting,
    /// Dragging the thumb of the scrollbar, which was taken this many rows below its top.
    Dragging { grab: usize },
}

/// Where the viewport is, and what the mouse has selected or is doing.
#[derive(Default)]
pub(crate) struct View {
    scroll: Scroll,
    selection: Option<Selection>,
    gesture: Option<Gesture>,
    clicks: Clicks,
}

impl View {
    /// The screen as rows: the viewport with the scrollbar and, when the latest is out of
    /// view, the button back to it; then the dock.
    pub(crate) fn compose(&mut self, layout: &Layout<'_>) -> Live {
        let total = layout.document.len();
        let viewport = layout.viewport();
        let top = self.scroll.top(total, viewport);
        let thumb = scroll::thumb(total, viewport, top);
        let button = self.button(layout);
        let mut rows: Vec<Line> = (0..viewport)
            .map(|row| {
                let mut line = layout.document.row(top + row).cloned().unwrap_or_default();
                if let Some(selection) = &self.selection {
                    line = selection.mark(top + row, &line);
                }
                if let Some(columns) = button.as_ref().filter(|_| row + 1 == viewport) {
                    line = with_button(&line, columns.start);
                }
                match &thumb {
                    Some(thumb) => with_scrollbar(&line, thumb.contains(&row), layout.width()),
                    None => line,
                }
            })
            .collect();
        let cursor = layout.dock.cursor.map(|cursor| Cursor {
            row: viewport + cursor.row,
            col: cursor.col,
        });
        rows.extend(layout.dock.rows.iter().cloned());
        Live { rows, cursor }
    }

    /// The columns of the last row of the viewport that the button back to the latest covers,
    /// while the latest is out of view.
    fn button(&self, layout: &Layout<'_>) -> Option<std::ops::Range<usize>> {
        let width = layout.width().saturating_sub(1);
        let columns = Span::new(JUMP, Style::PLAIN).width();
        (!self.scroll.is_following() && layout.viewport() > 0 && width > columns)
            .then(|| width - columns..width)
    }

    /// Scrolls half a viewport.
    pub(crate) fn scroll_half_page(&mut self, way: Way, layout: &Layout<'_>) {
        self.scroll
            .half_page(way, layout.document.len(), layout.viewport());
    }

    /// Goes to the latest, and follows it.
    pub(crate) fn follow(&mut self) {
        self.scroll.follow();
    }

    /// Takes in what the mouse did. Returns the text to copy when a selection was just made or
    /// a copy button pressed.
    pub(crate) fn mouse(
        &mut self,
        event: MouseEvent,
        layout: &Layout<'_>,
        now: Instant,
    ) -> Option<String> {
        let (column, row) = (usize::from(event.column), usize::from(event.row));
        let (total, viewport) = (layout.document.len(), layout.viewport());
        match event.kind {
            MouseEventKind::ScrollUp => self.scroll.up(WHEEL_ROWS, total, viewport),
            MouseEventKind::ScrollDown => self.scroll.down(WHEEL_ROWS, total, viewport),
            MouseEventKind::Down(MouseButton::Left) => return self.press(column, row, layout, now),
            MouseEventKind::Drag(MouseButton::Left) => self.drag(column, row, layout),
            MouseEventKind::Up(MouseButton::Left) => return self.release(layout),
            MouseEventKind::Down(_)
            | MouseEventKind::Drag(_)
            | MouseEventKind::Up(_)
            | MouseEventKind::Moved
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {}
        }
        None
    }

    /// Takes the scrollbar, a button or the start of a selection, whichever the press is on.
    /// Returns what a copy button it is on copies.
    fn press(
        &mut self,
        column: usize,
        row: usize,
        layout: &Layout<'_>,
        now: Instant,
    ) -> Option<String> {
        let (total, viewport) = (layout.document.len(), layout.viewport());
        if row >= viewport {
            return None;
        }
        let top = self.scroll.top(total, viewport);
        if column + 1 == layout.width()
            && let Some(thumb) = scroll::thumb(total, viewport, top)
        {
            let grab = if thumb.contains(&row) {
                row - thumb.start
            } else {
                thumb.len() / 2
            };
            self.gesture = Some(Gesture::Dragging { grab });
            self.drag_thumb(row, grab, layout);
            return None;
        }
        let on_button = self
            .button(layout)
            .is_some_and(|columns| row + 1 == viewport && columns.contains(&column));
        if on_button {
            self.scroll.follow();
            return None;
        }
        let at = Point {
            row: top + row,
            col: column,
        };
        let copy_button = layout
            .document
            .row(at.row)
            .filter(|line| column < line.width())
            .and_then(|line| line.copy_button.clone());
        if copy_button.is_some() {
            // Its row is shown selected, as a third click has it: that says the press was taken.
            self.selection = Some(Selection::begin(at, 3, &layout.document));
            return copy_button;
        }
        let clicks = self.clicks.press(at, now);
        self.selection = Some(Selection::begin(at, clicks, &layout.document));
        self.gesture = Some(Gesture::Selecting);
        None
    }

    fn drag(&mut self, column: usize, row: usize, layout: &Layout<'_>) {
        match self.gesture {
            Some(Gesture::Dragging { grab }) => self.drag_thumb(row, grab, layout),
            Some(Gesture::Selecting) => self.drag_selection(column, row, layout),
            None => {}
        }
    }

    fn drag_thumb(&mut self, row: usize, grab: usize, layout: &Layout<'_>) {
        let (total, viewport) = (layout.document.len(), layout.viewport());
        let top = scroll::top_for(row.saturating_sub(grab), total, viewport);
        self.scroll.to(top, total, viewport);
    }

    /// Extends the selection to the pointer, scrolling a row towards it when it is at an edge
    /// of the viewport or past it.
    fn drag_selection(&mut self, column: usize, row: usize, layout: &Layout<'_>) {
        let (total, viewport) = (layout.document.len(), layout.viewport());
        if row == 0 {
            self.scroll.up(1, total, viewport);
        } else if row + 1 >= viewport {
            self.scroll.down(1, total, viewport);
        }
        let top = self.scroll.top(total, viewport);
        let at = Point {
            row: top + row.min(viewport.saturating_sub(1)),
            col: column.min(layout.width().saturating_sub(2)),
        };
        if let Some(selection) = &mut self.selection {
            selection.drag_to(at, &layout.document);
        }
    }

    /// The selection is made when the button is let go. A click makes none, and takes the one
    /// there was away.
    fn release(&mut self, layout: &Layout<'_>) -> Option<String> {
        let gesture = self.gesture.take()?;
        let selection = self
            .selection
            .as_ref()
            .filter(|_| gesture == Gesture::Selecting)?;
        if selection.is_a_click() {
            self.selection = None;
            return None;
        }
        Some(selection.text(&layout.document)).filter(|text| !text.is_empty())
    }
}

/// `line` with the scrollbar after it, at the last column.
fn with_scrollbar(line: &Line, on_thumb: bool, width: usize) -> Line {
    let mut line = fitted(line, width.saturating_sub(1));
    line.spans.push(if on_thumb {
        Span::new(THUMB, Style::of(Role::Muted))
    } else {
        Span::new(TRACK, Style::part(Part::Border))
    });
    line
}

/// `line` cut at column `from` and ended with the button back to the latest.
fn with_button(line: &Line, from: usize) -> Line {
    let mut line = fitted(line, from);
    line.spans
        .push(Span::new(JUMP, Style::of(Role::Accent).reverse()));
    line
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crossterm::event::KeyModifiers;

    use super::*;
    use crate::graphics::Graphics;
    use crate::transcript::Transcript;

    const SIZE: Size = Size {
        width: 20,
        height: 6,
    };

    /// A conversation of `rows` rows, `row 1` to `row N`, with a dock of two rows.
    struct Scene {
        transcript: Transcript,
    }

    impl Scene {
        fn of(rows: usize) -> Self {
            let mut transcript = Transcript::default();
            transcript.push((1..=rows).map(|row| Line::plain(&format!("row {row}"))));
            transcript.fit(usize::from(SIZE.width) - 1, &mut Graphics::default());
            Self { transcript }
        }

        fn layout(&self) -> Layout<'_> {
            let dock = Live {
                rows: vec![Line::plain("> editor"), Line::plain("footer")],
                cursor: Some(Cursor { row: 0, col: 8 }),
            };
            Layout::new(SIZE, self.transcript.document(Vec::new()), dock)
        }
    }

    fn texts(frame: &Live) -> Vec<String> {
        frame.rows.iter().map(Line::text).collect()
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn press(view: &mut View, scene: &Scene, column: u16, row: u16, now: Instant) {
        let down = mouse(MouseEventKind::Down(MouseButton::Left), column, row);
        view.mouse(down, &scene.layout(), now);
    }

    fn release(view: &mut View, scene: &Scene, column: u16, row: u16) -> Option<String> {
        let up = mouse(MouseEventKind::Up(MouseButton::Left), column, row);
        view.mouse(up, &scene.layout(), Instant::now())
    }

    #[test]
    fn the_dock_stays_at_the_bottom_and_the_conversation_fills_what_is_above_it() {
        let scene = Scene::of(10);
        let mut view = View::default();

        let frame = view.compose(&scene.layout());

        let shown = texts(&frame);
        assert_eq!(shown.len(), 6);
        assert!(shown[0].starts_with("row 7"), "{shown:?}");
        assert!(shown[3].starts_with("row 10"), "{shown:?}");
        assert_eq!(shown[4], "> editor");
        assert_eq!(shown[5], "footer");
        assert_eq!(frame.cursor, Some(Cursor { row: 4, col: 8 }));
    }

    #[test]
    fn a_conversation_that_fits_sits_at_the_top_with_no_scrollbar() {
        let scene = Scene::of(2);
        let mut view = View::default();

        let shown = texts(&view.compose(&scene.layout()));

        assert_eq!(shown, ["row 1", "row 2", "", "", "> editor", "footer"]);
    }

    #[test]
    fn a_conversation_that_does_not_fit_has_a_scrollbar_in_the_last_column() {
        let scene = Scene::of(10);
        let mut view = View::default();

        let frame = view.compose(&scene.layout());

        let bar: Vec<String> = frame.rows[..4]
            .iter()
            .map(|row| row.text().chars().last().unwrap().to_string())
            .collect();
        assert_eq!(
            bar,
            ["│", "│", "│", "┃"],
            "the thumb is at the end: it follows"
        );
    }

    #[test]
    fn scrolling_up_shows_earlier_rows_and_a_way_back_to_the_latest() {
        let scene = Scene::of(20);
        let mut view = View::default();
        view.compose(&scene.layout());

        view.scroll_half_page(Way::Up, &scene.layout());
        let shown = texts(&view.compose(&scene.layout()));

        assert!(shown[0].starts_with("row 15"), "{shown:?}");
        assert!(shown[3].contains("↓ Jump to latest"), "{shown:?}");
        assert_eq!(shown[4], "> editor", "the dock does not move");
    }

    #[test]
    fn the_wheel_scrolls_a_few_rows_a_notch_wherever_the_pointer_is() {
        let scene = Scene::of(20);
        let mut view = View::default();
        view.compose(&scene.layout());

        view.mouse(
            mouse(MouseEventKind::ScrollUp, 3, 5),
            &scene.layout(),
            Instant::now(),
        );
        let shown = texts(&view.compose(&scene.layout()));

        assert!(shown[0].starts_with("row 14"), "{shown:?}");
    }

    #[test]
    fn what_is_being_read_stays_put_as_the_conversation_grows() {
        let mut scene = Scene::of(20);
        let mut view = View::default();
        view.compose(&scene.layout());
        view.scroll_half_page(Way::Up, &scene.layout());
        let before = texts(&view.compose(&scene.layout()));

        scene.transcript.push([Line::plain("row 21")]);
        scene
            .transcript
            .fit(usize::from(SIZE.width) - 1, &mut Graphics::default());

        // The thumb moves as the conversation grows; the text beside it does not.
        let text = |rows: &[String]| -> Vec<String> {
            rows.iter()
                .map(|row| row.chars().take(19).collect())
                .collect()
        };
        let after = texts(&view.compose(&scene.layout()));
        assert_eq!(text(&after)[..3], text(&before)[..3]);
    }

    #[test]
    fn a_click_on_the_button_goes_back_to_the_latest() {
        let scene = Scene::of(20);
        let mut view = View::default();
        view.compose(&scene.layout());
        view.scroll_half_page(Way::Up, &scene.layout());

        press(&mut view, &scene, 5, 3, Instant::now());
        let shown = texts(&view.compose(&scene.layout()));

        assert!(shown[3].starts_with("row 20"), "{shown:?}");
    }

    #[test]
    fn dragging_across_text_copies_it_when_the_button_is_let_go() {
        let scene = Scene::of(10);
        let mut view = View::default();
        view.compose(&scene.layout());

        press(&mut view, &scene, 4, 0, Instant::now());
        let drag = mouse(MouseEventKind::Drag(MouseButton::Left), 5, 1);
        view.mouse(drag, &scene.layout(), Instant::now());
        let copied = release(&mut view, &scene, 5, 1);

        assert_eq!(copied.as_deref(), Some("7\nrow 8"));
    }

    #[test]
    fn a_click_selects_nothing_and_copies_nothing() {
        let scene = Scene::of(10);
        let mut view = View::default();
        view.compose(&scene.layout());

        press(&mut view, &scene, 4, 0, Instant::now());

        assert_eq!(release(&mut view, &scene, 4, 0), None);
    }

    #[test]
    fn a_press_on_a_copy_button_copies_what_it_holds_and_a_selection_leaves_it_out() {
        let mut button = Line::plain("[copy]");
        button.copy_button = Some("the code".to_owned());
        let mut scene = Scene::of(1);
        scene.transcript.push([button]);
        scene
            .transcript
            .fit(usize::from(SIZE.width) - 1, &mut Graphics::default());
        let mut view = View::default();
        let down = |column| mouse(MouseEventKind::Down(MouseButton::Left), column, 1);

        let on_it = view.mouse(down(2), &scene.layout(), Instant::now());
        let beside_it = view.mouse(down(9), &scene.layout(), Instant::now());
        release(&mut view, &scene, 9, 1);
        press(&mut view, &scene, 0, 0, Instant::now());
        let drag = mouse(MouseEventKind::Drag(MouseButton::Left), 5, 1);
        view.mouse(drag, &scene.layout(), Instant::now());

        assert_eq!(on_it.as_deref(), Some("the code"));
        assert_eq!(beside_it, None);
        assert_eq!(release(&mut view, &scene, 5, 1).as_deref(), Some("row 1"));
    }

    #[test]
    fn a_selection_is_shown_reversed_and_stays_on_its_text_as_the_view_scrolls() {
        let scene = Scene::of(20);
        let mut view = View::default();
        view.compose(&scene.layout());
        let now = Instant::now();
        press(&mut view, &scene, 1, 3, now);
        press(&mut view, &scene, 1, 3, now + Duration::from_millis(100));
        view.mouse(
            mouse(MouseEventKind::Up(MouseButton::Left), 1, 3),
            &scene.layout(),
            now,
        );

        let reversed = |view: &mut View| -> Vec<String> {
            let frame = view.compose(&scene.layout());
            frame
                .rows
                .iter()
                .flat_map(|row| &row.spans)
                .filter(|span| span.style.modifiers != 0 && span.text != JUMP)
                .map(|span| span.text.clone())
                .collect()
        };
        assert_eq!(reversed(&mut view), ["row"]);

        view.scroll_half_page(Way::Up, &scene.layout());
        assert_eq!(
            reversed(&mut view),
            [] as [String; 0],
            "the row left the viewport"
        );
        view.scroll_half_page(Way::Down, &scene.layout());
        assert_eq!(reversed(&mut view), ["row"]);
    }

    #[test]
    fn dragging_the_thumb_scrolls_in_proportion() {
        let scene = Scene::of(40);
        let mut view = View::default();
        view.compose(&scene.layout());
        let last_column = SIZE.width - 1;

        press(&mut view, &scene, last_column, 3, Instant::now());
        let drag = mouse(MouseEventKind::Drag(MouseButton::Left), last_column, 0);
        view.mouse(drag, &scene.layout(), Instant::now());

        let shown = texts(&view.compose(&scene.layout()));
        assert!(shown[0].starts_with("row 1"), "{shown:?}");
    }

    #[test]
    fn a_dock_taller_than_the_screen_shows_its_bottom_and_leaves_no_viewport() {
        let transcript = Transcript::default();
        let dock = Live {
            rows: (1..=9).map(|n| Line::plain(&format!("dock {n}"))).collect(),
            cursor: Some(Cursor { row: 8, col: 0 }),
        };
        let layout = Layout::new(SIZE, transcript.document(Vec::new()), dock);
        let mut view = View::default();

        let frame = view.compose(&layout);

        assert_eq!(texts(&frame)[0], "dock 4");
        assert_eq!(frame.cursor, Some(Cursor { row: 5, col: 0 }));
    }
}
