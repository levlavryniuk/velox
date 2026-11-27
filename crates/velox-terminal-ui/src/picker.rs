//! A list to choose from, with a filter box and a detail pane. It takes the editor's place in
//! the bottom of the screen while it is open.

use crossterm::event::KeyEvent;

use crate::fuzzy;
use crate::keymap::{
    self, Actions, Asked, DialogAction, Key, KeyAction, Keymap, Kind, PickerAction, Reaction,
};
use crate::scroll::Way;
use crate::style::{Line, Role, Span, Style, sanitize};
use crate::theme::Part;

/// The most list rows shown at once; the list scrolls to keep the selection in view.
const MAX_LIST_ROWS: usize = 8;
/// Rows of the dock the picker leaves to the footer and the terminal's edge.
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
    /// Spans at the end of the row, after the note, such as colour swatches. They are shortened
    /// from the right, and in the end dropped, to leave room for the widest label of the list.
    pub(crate) trail: Vec<Span>,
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
    /// The user scrolled the conversation behind the picker, this way.
    Scrolled(Way),
}

impl<T> From<Asked<Self>> for Pick<T> {
    fn from(asked: Asked<Self>) -> Self {
        match asked {
            Asked::Acted(pick) => pick,
            Asked::Cancelled => Self::Cancelled,
            Asked::Scrolled(way) => Self::Scrolled(way),
        }
    }
}

/// What the picker draws, and where the text cursor goes in it.
pub(crate) struct View {
    pub(crate) rows: Vec<Line>,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
}

/// How the entries of a picker fall into groups, which are told apart by a heading each and are
/// always listed in the order they are given here, whatever the filter ranks first.
struct Groups<T> {
    names: &'static [&'static str],
    /// The group of an entry, as an index into `names`.
    of: fn(&T) -> usize,
}

/// A key worth a mention in the hint line of a picker that others do not have.
struct ExtraHint {
    action: KeyAction,
    what: &'static str,
}

pub(crate) struct Picker<T> {
    title: String,
    entries: Vec<Entry<T>>,
    groups: Option<Groups<T>>,
    extra_hint: Option<ExtraHint>,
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
            groups: None,
            extra_hint: None,
            query: String::new(),
            visible,
            cursor: selected,
        }
    }

    /// Lists the entries in groups, `names` being their headings in order and `of` telling which
    /// each entry is in. The entries are expected to come in that order already.
    pub(crate) fn grouped(mut self, names: &'static [&'static str], of: fn(&T) -> usize) -> Self {
        self.groups = Some(Groups { names, of });
        self
    }

    /// Adds `what` to the hint line, with the first key `action` has, for as long as it has one.
    pub(crate) fn hinting(mut self, action: impl Into<KeyAction>, what: &'static str) -> Self {
        self.extra_hint = Some(ExtraHint {
            action: action.into(),
            what,
        });
        self
    }

    /// Applies `key` as the keymap's picker Focus has it: an action, or else typed into the
    /// filter.
    pub(crate) fn handle(&mut self, key: KeyEvent, keymap: &Keymap) -> Pick<T> {
        keymap
            .route_question(Key::from_event(key), |action| self.perform(action))
            .map_or_else(|| self.type_into_filter(key), Pick::from)
    }

    /// Like [`handle`](Self::handle) for a picker whose own actions are of kind `A`, which come
    /// before the picker's: `own` carries each out, and declines when there is nothing for it to
    /// do.
    pub(crate) fn handle_with<A: Actions>(
        &mut self,
        key: KeyEvent,
        keymap: &Keymap,
        mut own: impl FnMut(&mut Self, A) -> Reaction<Pick<T>>,
    ) -> Pick<T> {
        let routed = keymap.route(
            &keymap::specialised_picker(A::FOCUS),
            Key::from_event(key),
            |action| {
                if let Some(action) = A::found_in(action) {
                    own(self, action)
                } else if let Some(action) = PickerAction::found_in(action) {
                    self.perform(action)
                } else {
                    // The chain holds no other Focus than the ones every question shares.
                    Asked::shared(action).map_or(Reaction::Declines, |asked| {
                        Reaction::Acts(Pick::from(asked))
                    })
                }
            },
        );
        routed.unwrap_or_else(|| self.type_into_filter(key))
    }

    /// Types `key`, when it is a character, into the filter.
    fn type_into_filter(&mut self, key: KeyEvent) -> Pick<T> {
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
            PickerAction::ClearFilter if self.query.is_empty() => return Reaction::Declines,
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

    /// The value of the entry the cursor is on; `None` while no entry matches the filter.
    pub(crate) fn under_cursor(&self) -> Option<&T> {
        self.selected().map(|entry| &entry.value)
    }

    /// Puts `entries` in the picker's place and lists them as the filter, which stays as it is,
    /// says. The cursor goes to the first of them that `cursor_on` picks, or the top if none.
    pub(crate) fn replace_entries(
        &mut self,
        entries: Vec<Entry<T>>,
        cursor_on: impl Fn(&T) -> bool,
    ) {
        self.entries = entries;
        self.refilter();
        self.cursor = self
            .visible
            .iter()
            .position(|index| {
                self.entries
                    .get(*index)
                    .is_some_and(|entry| cursor_on(&entry.value))
            })
            .unwrap_or_default();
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
        if let Some(groups) = &self.groups {
            // Stable, so that each group is still best match first.
            self.visible.sort_by_key(|index| {
                self.entries
                    .get(*index)
                    .map(|entry| (groups.of)(&entry.value))
            });
        }
        self.cursor = 0;
    }

    /// Whether the groups have headings: they do once an entry is in any group but the last,
    /// which is where entries are until they are told apart. Whether they do does not depend on
    /// the filter, so that headings do not come and go as the user types.
    fn has_headings(&self) -> bool {
        let Some(groups) = &self.groups else {
            return false;
        };
        let last = groups.names.len().saturating_sub(1);
        self.entries
            .iter()
            .any(|entry| (groups.of)(&entry.value) != last)
    }

    /// The group of the entry at `position` among those that match the filter.
    fn group_at(&self, position: usize) -> Option<usize> {
        let groups = self.groups.as_ref()?;
        let entry = self.entries.get(*self.visible.get(position)?)?;
        Some((groups.of)(&entry.value))
    }

    /// The heading to show above the entry at `position`, when it starts a group or the part of
    /// the list that is in view, which starts at `start`.
    fn heading_above(&self, position: usize, start: usize) -> Option<Line> {
        let groups = self.groups.as_ref().filter(|_| self.has_headings())?;
        let group = self.group_at(position)?;
        let starts_group = position == start
            || position
                .checked_sub(1)
                .is_none_or(|before| self.group_at(before) != Some(group));
        starts_group.then(|| {
            Line::styled(
                &format!(
                    "{GUTTER}  {}",
                    groups.names.get(group).copied().unwrap_or_default()
                ),
                Style::of(Role::Muted),
            )
        })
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
        let hint = self.hint(width, keymap);
        let headings = self
            .groups
            .as_ref()
            .filter(|_| self.has_headings())
            .map_or(0, |groups| groups.names.len());
        let fixed = 2 + usize::from(!detail.is_empty()) + detail.len() + 1 + headings;
        let room = height.saturating_sub(RESERVED_ROWS + fixed);
        let list_rows = room.clamp(1, MAX_LIST_ROWS);

        let mut rows = vec![self.title_line(note), self.query_line()];
        let (start, end) = self.window(list_rows);
        let widest = self.widest_label();
        for position in start..end {
            rows.extend(self.heading_above(position, start));
            rows.extend(self.row(position, width, widest));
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
                Style::part(Part::Border),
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

    /// The line of keys at the bottom of a picker, as the keymap has them: a key whose action the
    /// user turned off is left out.
    fn hint(&self, width: usize, keymap: &Keymap) -> Line {
        let moving = keymap
            .label_pair(PickerAction::Up, PickerAction::Down)
            .map(|keys| format!("{keys} move"));
        let choose = keymap.label(PickerAction::Choose);
        let cancel = keymap.label(DialogAction::Cancel);
        let row = if width < 44 {
            row_of([moving, choose, cancel])
        } else {
            let extra = self
                .extra_hint
                .as_ref()
                .and_then(|hint| Some(format!("{} {}", keymap.label(hint.action)?, hint.what)));
            let choose = choose.map(|key| format!("{key} choose"));
            let cancel = cancel.map(|key| format!("{key} cancel"));
            let filtering = Some("type to filter".to_owned());
            let full = row_of([
                moving.clone(),
                filtering,
                choose.clone(),
                extra.clone(),
                cancel.clone(),
            ]);
            // What this picker adds is worth more than the reminder that typing filters.
            let fits = GUTTER.len() + full.chars().count() <= width;
            if fits || extra.is_none() {
                full
            } else {
                row_of([moving, choose, extra, cancel])
            }
        };
        Line::styled(&format!("{GUTTER}{row}"), Style::of(Role::Dim))
    }

    fn title_line(&self, note: &str) -> Line {
        let counts = format!("{} of {}", self.visible.len(), self.entries.len());
        title_line(&self.title, &[&counts, note])
    }

    fn query_line(&self) -> Line {
        Line::new(vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new("> ", Style::part(Part::Prompt)),
            Span::new(&self.query, Style::PLAIN),
        ])
    }

    /// The slice of `visible` to show, `rows` long at most, with the selection inside it.
    fn window(&self, rows: usize) -> (usize, usize) {
        let start = (self.cursor + 1).saturating_sub(rows);
        (start, (start + rows).min(self.visible.len()))
    }

    /// The columns of the longest label of the list, whatever the filter shows, so that what a
    /// row has to give up for it does not change as the user types.
    fn widest_label(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| entry.label.chars().count())
            .max()
            .unwrap_or_default()
    }

    fn row(&self, position: usize, width: usize, widest: usize) -> Option<Line> {
        let entry = self.entries.get(*self.visible.get(position)?)?;
        let selected = position == self.cursor;
        let (marker, style) = if selected {
            (Style::part(Part::Pointer), Style::of(Role::Accent))
        } else {
            (Style::PLAIN, Style::PLAIN)
        };
        let note = entry.note.chars().count();
        let spare = width.saturating_sub(GUTTER.len() + MARKER_WIDTH + widest + note + 2);
        let trail = fitted(&entry.trail, spare);
        let trail_width: usize = trail.iter().map(Span::width).sum();
        let reserved = note + trail_width + usize::from(trail_width > 0 && note > 0);
        let room = width.saturating_sub(GUTTER.len() + MARKER_WIDTH + reserved + 2);
        let label: String = entry.label.chars().take(room).collect();
        let used = GUTTER.len() + MARKER_WIDTH + label.chars().count() + reserved;
        let pad = " ".repeat(width.saturating_sub(used).max(1));
        let mut spans = vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new(if selected { "▸ " } else { "  " }, marker),
            Span::new(&label, style),
            Span::new(&pad, Style::PLAIN),
            Span::new(&entry.note, Style::of(Role::Muted)),
        ];
        if note > 0 && trail_width > 0 {
            spans.push(Span::new(" ", Style::PLAIN));
        }
        spans.extend(trail);
        Some(Line::new(spans))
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

/// The leading `spans` that fit in `room` columns.
fn fitted(spans: &[Span], room: usize) -> Vec<Span> {
    let mut used = 0;
    spans
        .iter()
        .take_while(|span| {
            used += span.width();
            used <= room
        })
        .cloned()
        .collect()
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
            trail: Vec::new(),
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
    fn ctrl_u_clears_the_filter_and_with_nothing_to_clear_scrolls_the_conversation() {
        let mut picker = picker();
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        press(&mut picker, KeyCode::Char('g'));

        assert_eq!(picker.handle(ctrl_u, &Keymap::default()), Pick::Open);
        assert!(shown(&picker)[0].contains("3 of 3"), "{:?}", shown(&picker));
        assert_eq!(
            picker.handle(ctrl_u, &Keymap::default()),
            Pick::Scrolled(Way::Up)
        );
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
            trail: Vec::new(),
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
                trail: Vec::new(),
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
