//! A list to choose from, with a filter box and a detail pane. It takes the editor's place in
//! the live area while it is open.

use crossterm::event::KeyEvent;

use crate::fuzzy;
use crate::keymap::{Asked, DialogAction, Key, Keymap, PickerAction, Reaction};
use crate::style::{Line, Role, Span, Style, sanitize};

/// The most list rows shown at once; the list scrolls to keep the selection in view.
const MAX_LIST_ROWS: usize = 8;
/// Rows of the live area the picker leaves to the footer and the terminal's edge.
const RESERVED_ROWS: usize = 2;
/// How many entries Page Up and Page Down move by.
const PAGE: usize = 5;
pub(crate) const GUTTER: &str = " ";
/// The columns the selection marker takes.
const MARKER_WIDTH: usize = 2;

/// One choice: what the list shows, what the detail pane shows while it is selected, and what
/// choosing it yields.
pub(crate) struct Entry<T> {
    pub(crate) label: String,
    /// Shown right of the label, in a muted style.
    pub(crate) note: String,
    pub(crate) detail: Vec<Line>,
    pub(crate) value: T,
}

/// What a key did to the picker.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pick<T> {
    /// The picker is still open.
    Open,
    /// The user chose this entry.
    Chosen(T),
    /// The user gave up.
    Cancelled,
}

/// What the picker draws, and where the text cursor goes in it.
pub(crate) struct View {
    pub(crate) rows: Vec<Line>,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
}

pub(crate) struct Picker<T> {
    title: String,
    entries: Vec<Entry<T>>,
    query: String,
    /// The entries that match the query, best first, as indices into `entries`.
    visible: Vec<usize>,
    /// The selection, as an index into `visible`.
    cursor: usize,
}

impl<T: Clone> Picker<T> {
    /// A picker over `entries` with entry `selected` under the cursor.
    pub(crate) fn new(title: &str, entries: Vec<Entry<T>>, selected: usize) -> Self {
        let visible = (0..entries.len()).collect();
        Self {
            title: title.to_owned(),
            entries,
            query: String::new(),
            visible,
            cursor: selected,
        }
    }

    /// Applies `key` as the keymap's picker Focus has it: an action, or else typed into the
    /// filter.
    pub(crate) fn handle(&mut self, key: KeyEvent, keymap: &Keymap) -> Pick<T> {
        match keymap.route_question(Key::from_event(key), |action| self.perform(action)) {
            Some(Asked::Acted(pick)) => return pick,
            Some(Asked::Cancelled) => return Pick::Cancelled,
            None => {}
        }
        if let Some(typed) = Key::typed(key) {
            self.query.push_str(&sanitize(&typed.to_string()));
            self.refilter();
        }
        Pick::Open
    }

    /// Carries out `action`, which declines when there is nothing for it to do.
    fn perform(&mut self, action: PickerAction) -> Reaction<Pick<T>> {
        match action {
            PickerAction::Choose => {
                return self.selected().map_or(Reaction::Declines, |entry| {
                    Reaction::Acts(Pick::Chosen(entry.value.clone()))
                });
            }
            PickerAction::Up => self.move_by(-1),
            PickerAction::Down => self.move_by(1),
            PickerAction::PageUp => self.move_by(-PAGE.cast_signed()),
            PickerAction::PageDown => self.move_by(PAGE.cast_signed()),
            PickerAction::DeleteBack => {
                self.query.pop();
                self.refilter();
            }
            PickerAction::ClearFilter => {
                self.query.clear();
                self.refilter();
            }
        }
        Reaction::Acts(Pick::Open)
    }

    /// Adds pasted text to the filter.
    pub(crate) fn paste(&mut self, text: &str) {
        let line = text.lines().next().unwrap_or_default();
        self.query.push_str(&sanitize(line));
        self.refilter();
    }

    fn selected(&self) -> Option<&Entry<T>> {
        self.entries.get(*self.visible.get(self.cursor)?)
    }

    fn move_by(&mut self, delta: isize) {
        let last = self.visible.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(delta).min(last);
    }

    /// Narrows the list to what matches the query, keeping the selection on the best match.
    fn refilter(&mut self) {
        self.visible = fuzzy::rank(&self.entries, &self.query, |entry| &entry.label);
        self.cursor = 0;
    }

    /// The picker as rows for a terminal `width` columns wide and `height` rows tall.
    pub(crate) fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        self.view_noted(width, height, "", keymap)
    }

    /// Like [`view`](Self::view), with `note` at the end of the title line.
    pub(crate) fn view_noted(
        &self,
        width: usize,
        height: usize,
        note: &str,
        keymap: &Keymap,
    ) -> View {
        let detail = self.detail();
        let hint = hint(width, keymap);
        let fixed = 2 + usize::from(!detail.is_empty()) + detail.len() + 1;
        let room = height.saturating_sub(RESERVED_ROWS + fixed);
        let list_rows = room.clamp(1, MAX_LIST_ROWS);

        let mut rows = vec![self.title_line(note), self.query_line()];
        let (start, end) = self.window(list_rows);
        for position in start..end {
            rows.extend(self.row(position, width));
        }
        if self.visible.is_empty() {
            rows.push(Line::styled(
                &format!("{GUTTER}  no match"),
                Style::of(Role::Dim),
            ));
        }
        if !detail.is_empty() {
            rows.push(Line::styled(
                &format!("{GUTTER}{}", "─".repeat(width.saturating_sub(2))),
                Style::of(Role::Dim),
            ));
            rows.extend(detail);
        }
        rows.push(hint);
        View {
            rows,
            cursor_row: 1,
            cursor_col: GUTTER.len() + 2 + self.query.chars().count(),
        }
    }

    fn title_line(&self, note: &str) -> Line {
        let counts = format!("{} of {}", self.visible.len(), self.entries.len());
        title_line(&self.title, &[&counts, note])
    }

    fn query_line(&self) -> Line {
        Line::new(vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new("> ", Style::of(Role::Accent)),
            Span::new(&self.query, Style::PLAIN),
        ])
    }

    /// The slice of `visible` to show, `rows` long at most, with the selection inside it.
    fn window(&self, rows: usize) -> (usize, usize) {
        let start = (self.cursor + 1).saturating_sub(rows);
        (start, (start + rows).min(self.visible.len()))
    }

    fn row(&self, position: usize, width: usize) -> Option<Line> {
        let entry = self.entries.get(*self.visible.get(position)?)?;
        let selected = position == self.cursor;
        let (marker, style) = if selected {
            ("▸ ", Style::of(Role::Accent))
        } else {
            ("  ", Style::PLAIN)
        };
        let note = entry.note.chars().count();
        let room = width.saturating_sub(GUTTER.len() + MARKER_WIDTH + note + 2);
        let label: String = entry.label.chars().take(room).collect();
        let used = GUTTER.len() + MARKER_WIDTH + label.chars().count() + note;
        let pad = " ".repeat(width.saturating_sub(used).max(1));
        Some(Line::new(vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new(marker, style),
            Span::new(&label, style),
            Span::new(&pad, Style::PLAIN),
            Span::new(&entry.note, Style::of(Role::Muted)),
        ]))
    }

    /// The selected entry's detail, indented under the list.
    fn detail(&self) -> Vec<Line> {
        self.selected().map_or_else(Vec::new, |entry| {
            entry
                .detail
                .iter()
                .map(|line| {
                    let mut spans = vec![Span::new(&format!("{GUTTER}  "), Style::PLAIN)];
                    spans.extend(line.spans.iter().cloned());
                    Line::new(spans)
                })
                .collect()
        })
    }
}

/// The title of a dialog, with the dim `notes` that matter beside it (the ones that are empty
/// are left out).
pub(crate) fn title_line(title: &str, notes: &[&str]) -> Line {
    let notes: Vec<&str> = notes
        .iter()
        .copied()
        .filter(|note| !note.is_empty())
        .collect();
    let mut spans = vec![
        Span::new(GUTTER, Style::PLAIN),
        Span::new(title, Style::of(Role::Accent).bold()),
    ];
    if !notes.is_empty() {
        spans.push(Span::new(
            &format!("  {}", notes.join(" · ")),
            Style::of(Role::Dim),
        ));
    }
    Line::new(spans)
}

/// The line of keys at the bottom of a picker, as the keymap has them: a key whose action the
/// user turned off is left out.
fn hint(width: usize, keymap: &Keymap) -> Line {
    let moving = keymap
        .label_pair(PickerAction::Up, PickerAction::Down)
        .map(|keys| format!("{keys} move"));
    let choose = keymap.label(PickerAction::Choose);
    let cancel = keymap.label(DialogAction::Cancel);
    let parts = if width < 44 {
        vec![moving, choose, cancel]
    } else {
        vec![
            moving,
            Some("type to filter".to_owned()),
            choose.map(|key| format!("{key} choose")),
            cancel.map(|key| format!("{key} cancel")),
        ]
    };
    Line::styled(&format!("{GUTTER}{}", row_of(parts)), Style::of(Role::Dim))
}

/// The `parts` that are there, lowercase and set apart by dots, as a line of hints reads.
pub(crate) fn row_of(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ").to_lowercase()
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    fn press(picker: &mut Picker<u8>, code: KeyCode) -> Pick<u8> {
        picker.handle(KeyEvent::new(code, KeyModifiers::NONE), &Keymap::default())
    }

    fn picker() -> Picker<u8> {
        let entry = |label: &str, value| Entry {
            label: label.to_owned(),
            note: String::new(),
            detail: Vec::new(),
            value,
        };
        Picker::new(
            "Pick",
            vec![entry("alpha", 1), entry("beta", 2), entry("gamma", 3)],
            0,
        )
    }

    fn shown(picker: &Picker<u8>) -> Vec<String> {
        picker
            .view(60, 20, &Keymap::default())
            .rows
            .iter()
            .map(Line::text)
            .collect()
    }

    #[test]
    fn enter_chooses_what_the_cursor_is_on() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Down);

        assert_eq!(press(&mut picker, KeyCode::Enter), Pick::Chosen(2));
    }

    #[test]
    fn the_cursor_stops_at_the_ends() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Up);
        press(&mut picker, KeyCode::PageDown);
        press(&mut picker, KeyCode::Down);

        assert_eq!(press(&mut picker, KeyCode::Enter), Pick::Chosen(3));
    }

    #[test]
    fn typing_filters_and_the_best_match_is_selected() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Down);
        press(&mut picker, KeyCode::Char('g'));

        assert_eq!(press(&mut picker, KeyCode::Enter), Pick::Chosen(3));
        assert!(shown(&picker)[0].contains("1 of 3"), "{:?}", shown(&picker));
    }

    #[test]
    fn nothing_is_chosen_when_nothing_matches() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('z'));

        assert_eq!(press(&mut picker, KeyCode::Enter), Pick::Open);
        assert!(shown(&picker).iter().any(|row| row.contains("no match")));
    }

    #[test]
    fn the_notes_line_up_whatever_row_is_selected() {
        let entry = |label: &str, value| Entry {
            label: label.to_owned(),
            note: "100k".to_owned(),
            detail: Vec::new(),
            value,
        };
        let picker = Picker::new("Pick", vec![entry("alpha", 1), entry("beta", 2)], 0);

        let rows = picker.view(30, 20, &Keymap::default()).rows;

        assert_eq!(
            rows[2].width(),
            rows[3].width(),
            "{:?}",
            rows[2..4].iter().map(Line::text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn escape_gives_up() {
        let mut picker = picker();

        assert_eq!(press(&mut picker, KeyCode::Esc), Pick::Cancelled);
    }

    #[test]
    fn the_list_scrolls_to_keep_the_selection_in_view() {
        let entries = (0..20)
            .map(|index| Entry {
                label: format!("entry {index}"),
                note: String::new(),
                detail: Vec::new(),
                value: index,
            })
            .collect();
        let mut picker = Picker::new("Pick", entries, 15);

        let rows: Vec<String> = picker
            .view(60, 20, &Keymap::default())
            .rows
            .iter()
            .map(Line::text)
            .collect();

        assert!(
            rows.iter().any(|row| row.contains("▸ entry 15")),
            "{rows:?}"
        );
        assert!(!rows.iter().any(|row| row.contains("entry 0")), "{rows:?}");
        picker.move_by(100);
        assert_eq!(press(&mut picker, KeyCode::Enter), Pick::Chosen(19));
    }
}
