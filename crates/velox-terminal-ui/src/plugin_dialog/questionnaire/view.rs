//! How a questionnaire looks, top to bottom: the tab strip (a single question has its header as a
//! title instead) and the question, or on the Submit tab the review's heading; the rows, which
//! scroll between what stays put when they do not fit; the note being written, if one is; and
//! last the keys for what is on show.
//!
//! A row reads `▸ 1. Label`, with `[x]` before the label on a multi-select question, and what
//! the option means hanging under the label. The last row is "Type something.", which is the
//! editor while the cursor is on it, and a saved note shows under it. The preview of the option
//! under the cursor sits beside the rows on a wide terminal, and under them on a narrow one.

use unicode_width::UnicodeWidthStr;

use super::scroll::{self, DOWN, Scrolling, UP, Window};
use super::{Answering, Questionnaire, first_line, preview, review, tabs, written};
use crate::editor::PAD;
use crate::footer::truncate;
use crate::geometry::Cursor;
use crate::keymap::{DialogAction, InputAction, Keymap, QuestionnaireAction};
use crate::picker::{GUTTER, View, row_of, title_line};
use crate::plugin_dialog::{Rows, hint};
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::wrap::wrap;

/// What a blank "Type something." row says.
const PLACEHOLDER: &str = "Type something.";
/// The columns the cursor's marker takes, `▸ ` or blank.
const MARKER_WIDTH: usize = 2;
/// The columns a row's number takes, `1.`.
const NUMBER_WIDTH: usize = 2;
/// The columns a multi-select row's box takes, ` [x]`.
const BOX_WIDTH: usize = 4;
/// The share of the screen's rows a questionnaire takes at most, in tenths.
const SHARE_OF_SCREEN: usize = 7;
/// The rows a questionnaire may always take, however short the screen, if it has them.
const MIN_ROWS: usize = 12;
/// The width from which a preview sits beside the rows rather than under them.
const BESIDE_FROM: usize = 100;
/// The fewest columns the rows take beside a preview.
const MIN_COLUMN: usize = 32;
/// The share of the width the rows take beside a preview, in tenths.
const COLUMN_SHARE: usize = 4;
/// What the note on the whole questionnaire is called.
const ON_ALL: &str = "all questions";

pub(super) fn view(
    questionnaire: &Questionnaire,
    width: usize,
    rows: Rows,
    queue: &str,
    keymap: &Keymap,
) -> View {
    let current = questionnaire.current();
    let mut top = vec![match current {
        Some(question) if questionnaire.is_single() => {
            title_line(&question.question.header, &[queue])
        }
        _ => tabs::strip(questionnaire, width, queue),
    }];
    top.push(Line::rule(width));
    match current {
        Some(question) => top.extend(question_lines(question, width)),
        None => top.push(review::heading()),
    }
    let mut bottom = Vec::new();
    let note_cursor = questionnaire
        .noting
        .then(|| note_rows(questionnaire, width, &mut bottom));
    bottom.push(keys(questionnaire, width, keymap));

    // The two edges, the rows around the window, are blank but for the marks.
    let fixed = top.len() + 2 + bottom.len();
    let room = height_cap(rows).saturating_sub(fixed).max(1);
    let window = match current {
        Some(question) => body(question, width, room, questionnaire.noting),
        None => review::rows(questionnaire, width).window(room),
    };

    let mut lines = top;
    lines.push(scroll::edge(width, window.above, UP));
    let window_start = lines.len();
    lines.extend(window.rows);
    lines.push(scroll::edge(width, window.below, DOWN));
    let bottom_start = lines.len();
    lines.extend(bottom);
    let cursor = match note_cursor {
        Some(cursor) => Cursor {
            row: bottom_start + cursor.row,
            col: cursor.col,
        },
        None => Cursor {
            row: window_start + window.cursor.row,
            col: window.cursor.col,
        },
    };
    View {
        rows: lines,
        cursor_row: cursor.row,
        cursor_col: cursor.col,
    }
}

/// The most rows a questionnaire takes: its share of the screen, but at least [`MIN_ROWS`] or
/// the whole of a screen shorter than that, and never more than leaves the footer its row.
fn height_cap(rows: Rows) -> usize {
    (rows.screen * SHARE_OF_SCREEN / 10)
        .max(MIN_ROWS)
        .min(rows.screen)
        .min(rows.spare.saturating_sub(1))
}

/// The width the text of an answer is laid out at, as the editor counts it, on a terminal
/// `width` columns wide.
pub(super) fn answer_width(width: usize, multi_select: bool) -> usize {
    width.saturating_sub(indent(multi_select)) + PAD
}

/// Where the label of a row starts, after its lead and a space.
fn indent(multi_select: bool) -> usize {
    lead_width(multi_select) + 1
}

/// The columns of the lead of a row, up to the space before its label.
fn lead_width(multi_select: bool) -> usize {
    GUTTER.len() + MARKER_WIDTH + NUMBER_WIDTH + if multi_select { BOX_WIDTH } else { 0 }
}

/// The question's text, which stays put over the rows.
fn question_lines(question: &Answering, width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for (index, line) in question.question.question.lines().enumerate() {
        let mut spans = vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new(line, Style::PLAIN),
        ];
        if question.question.multi_select && index == 0 {
            spans.push(Span::new("  pick any", Style::of(Role::Dim)));
        }
        let line = Line::new(spans).with_hang(vec![Span::new(GUTTER, Style::PLAIN)]);
        lines.extend(wrap(&line, width));
    }
    lines
}

/// The rows of `question` in view in `room` rows: its own, with the preview of the option under
/// the cursor beside them or under them. Its saved note is under its rows unless it is `noting`.
fn body(question: &Answering, width: usize, room: usize, noting: bool) -> Window {
    match question.preview() {
        Some(markdown) if width >= BESIDE_FROM => beside(question, markdown, width, room, noting),
        Some(markdown) => stacked(question, markdown, width, room, noting),
        None => question_rows(question, width, noting).window(room),
    }
}

/// The rows of `question` in a column on the left, and the `markdown` of the preview in a box at
/// their right.
fn beside(question: &Answering, markdown: &str, width: usize, room: usize, noting: bool) -> Window {
    let column = (width * COLUMN_SHARE / 10).max(MIN_COLUMN).min(width);
    // A column of rows a column narrower than its share keeps them off the box.
    let own = question_rows(question, column.saturating_sub(1), noting);
    let lines = room.saturating_sub(preview::BORDERS).max(1);
    // The box ends a column short of the edge, where the window's marks are.
    let boxed = preview::boxed(markdown, width.saturating_sub(column + 1), lines);
    let height = own.rows.len().max(boxed.len()).min(room);
    let mut window = own.window(height);
    window.rows.resize_with(height, Line::blank);
    let mut boxed = boxed.into_iter();
    window.rows = window
        .rows
        .into_iter()
        .map(|row| {
            let pad = column.saturating_sub(row.width());
            let mut spans = row.spans;
            spans.push(Span::new(&" ".repeat(pad), Style::PLAIN));
            spans.extend(boxed.next().unwrap_or_default().spans);
            Line::new(spans)
        })
        .collect();
    window
}

/// The rows of `question`, and the `markdown` of the preview in a box under them, which has the
/// room the rows leave, or a few lines when they leave less.
fn stacked(
    question: &Answering,
    markdown: &str,
    width: usize,
    room: usize,
    noting: bool,
) -> Window {
    let mut all = question_rows(question, width, noting);
    let lines = room
        .saturating_sub(all.rows.len() + preview::BORDERS)
        .max(preview::MIN_LINES);
    let gutter = vec![Span::new(GUTTER, Style::PLAIN)];
    // The box ends a column short of the edge, where the window's marks are.
    let boxed = preview::boxed(markdown, width.saturating_sub(GUTTER.len() + 1), lines);
    all.rows.extend(
        boxed
            .into_iter()
            .map(|row| row.prefixed(gutter.clone(), Vec::new())),
    );
    all.focus.end = all.rows.len();
    all.window(room)
}

/// The options of `question` and its "Type something." row at `width` columns, with the note
/// under them unless it is `noting`, which shows the note in its editor instead.
fn question_rows(question: &Answering, width: usize, noting: bool) -> Scrolling {
    let multi_select = question.question.multi_select;
    let mut rows = Vec::new();
    let mut focus = 0..0;
    let mut cursor = Cursor {
        row: 0,
        col: indent(multi_select),
    };
    for index in 0..question.question.options.len() {
        let option = option_rows(question, index, width);
        if index == question.cursor {
            focus = rows.len()..rows.len() + option.len();
            cursor.row = rows.len();
        }
        rows.extend(option);
    }
    let typed_start = rows.len();
    if let Some(writing) = typed_rows(question, width, &mut rows) {
        focus = typed_start..rows.len();
        cursor = writing;
    }
    if !noting {
        rows.extend(saved_note(question, width));
    }
    Scrolling {
        rows,
        focus,
        cursor,
    }
}

/// The rows of option `index`: its label, and what it means under it.
fn option_rows(question: &Answering, index: usize, width: usize) -> Vec<Line> {
    let Some(option) = question.question.options.get(index) else {
        return Vec::new();
    };
    let multi_select = question.question.multi_select;
    let on = index == question.cursor;
    let ticked = question.ticked.get(index).copied().unwrap_or_default();
    let hang = vec![Span::new(&" ".repeat(indent(multi_select)), Style::PLAIN)];
    let label_style = if on {
        Style::of(Role::Accent)
    } else {
        Style::PLAIN
    };
    let mut spans = lead(on, index, multi_select.then_some(ticked));
    spans.push(Span::new(" ", Style::PLAIN));
    spans.push(Span::new(&option.label, label_style));
    if ticked && !multi_select {
        spans.push(Span::new(" ✓", Style::of(Role::Success)));
    }
    let mut lines = wrap(&Line::new(spans).with_hang(hang.clone()), width);
    for line in option.description.lines() {
        let line = Line::new(vec![Span::new(line, Style::of(Role::Muted))]);
        lines.extend(wrap(&line.prefixed(hang.clone(), hang.clone()), width));
    }
    lines
}

/// What comes before the label of row `index`, up to the space before it: the marker if the
/// cursor is on it, the row's number and, on a multi-select question, whether it is `ticked`.
fn lead(on: bool, index: usize, ticked: Option<bool>) -> Vec<Span> {
    let marker = if on {
        Span::new("▸ ", Style::part(Part::Pointer))
    } else {
        Span::new("  ", Style::PLAIN)
    };
    let mut spans = vec![
        Span::new(GUTTER, Style::PLAIN),
        marker,
        Span::new(&format!("{}.", index + 1), Style::PLAIN),
    ];
    if let Some(ticked) = ticked {
        spans.push(Span::new(
            if ticked { " [x]" } else { " [ ]" },
            Style::PLAIN,
        ));
    }
    spans
}

/// Adds the "Type something." row to `rows`: the placeholder while it is blank, else what is
/// typed. Where the cursor goes when it is on the row.
fn typed_rows(question: &Answering, width: usize, rows: &mut Vec<Line>) -> Option<Cursor> {
    let multi_select = question.question.multi_select;
    let on = question.is_writing();
    let typed = question.typed_text().is_some();
    let mut first = lead(on, question.typed_row(), multi_select.then_some(typed));
    let start = rows.len();
    if question.typed.text().is_empty() {
        first.push(Span::new(" ", Style::PLAIN));
        first.push(Span::new(PLACEHOLDER, Style::of(Role::Dim)));
        rows.push(Line::new(first));
        return on.then_some(Cursor {
            row: start,
            col: indent(multi_select),
        });
    }
    // The editor's rows start with its padding, which is the space after the lead.
    let set_in = lead_width(multi_select);
    let view = question.typed.view(answer_width(width, multi_select));
    let hang = Span::new(&" ".repeat(set_in), Style::PLAIN);
    for (index, row) in view.rows.into_iter().enumerate() {
        let before = if index == 0 {
            first.clone()
        } else {
            vec![hang.clone()]
        };
        rows.push(row.prefixed(before, Vec::new()));
    }
    on.then_some(Cursor {
        row: start + view.cursor_row,
        col: set_in + view.cursor_col,
    })
}

/// The question's note as it shows once saved, `note: …` under the rows; none while it has none.
fn saved_note(question: &Answering, width: usize) -> Option<Line> {
    let note = written(&question.note)?;
    let indent = indent(question.question.multi_select);
    let text = truncate(
        &format!("note: {}", first_line(&note)),
        width.saturating_sub(indent),
    );
    Some(Line::new(vec![
        Span::new(&" ".repeat(indent), Style::PLAIN),
        Span::new(&text, Style::of(Role::Muted)),
    ]))
}

/// Adds the note being written to `rows`, between rules, the top one saying what it is on. Where
/// the cursor goes among them.
fn note_rows(questionnaire: &Questionnaire, width: usize, rows: &mut Vec<Line>) -> Cursor {
    let on = questionnaire.current().map_or_else(
        || ON_ALL.to_owned(),
        |question| tabs::header(&question.question.header),
    );
    let title = format!("── note on {on} ");
    let border = Style::part(Part::Border);
    rows.push(Line::new(vec![
        Span::new(&title, border),
        Span::new(&"─".repeat(width.saturating_sub(title.width())), border),
    ]));
    let editor = questionnaire.note().view(width);
    let cursor = Cursor {
        row: rows.len() + editor.cursor_row,
        col: editor.cursor_col,
    };
    rows.extend(editor.rows);
    rows.push(Line::rule(width));
    cursor
}

/// The keys for what is on show, as the keymap has them: browsing a question, ticking on a
/// multi-select one, writing an answer, writing a note, or the Submit tab. A single question has
/// no tabs.
fn keys(questionnaire: &Questionnaire, width: usize, keymap: &Keymap) -> Line {
    if questionnaire.noting {
        return note_keys(width, keymap);
    }
    let key = |action: QuestionnaireAction, what: &str| {
        keymap.label(action).map(|key| format!("{key} {what}"))
    };
    let decline = keymap
        .label(DialogAction::Cancel)
        .map(|key| format!("{key} decline"));
    let next = key(QuestionnaireAction::NextTab, "next").filter(|_| !questionnaire.is_single());
    let note = key(QuestionnaireAction::Note, "note");
    let moving = keymap
        .label_pair(QuestionnaireAction::Up, QuestionnaireAction::Down)
        .map(|keys| format!("{keys} move"));
    let (long, short) = match questionnaire.current() {
        None => {
            let submit = key(QuestionnaireAction::Choose, "submit");
            let note = key(QuestionnaireAction::Note, "note on all");
            let back = key(QuestionnaireAction::PrevTab, "back");
            (
                row_of([submit.clone(), note.clone(), back, decline.clone()]),
                row_of([submit, note, decline]),
            )
        }
        Some(question) if question.is_writing() => {
            let answer = keymap
                .label(InputAction::Submit)
                .map(|key| format!("{key} answer"));
            (
                row_of([answer.clone(), newline(keymap), moving, decline.clone()]),
                row_of([answer, decline]),
            )
        }
        Some(question) if question.question.multi_select => {
            let tick = key(QuestionnaireAction::Toggle, "tick");
            let done = key(QuestionnaireAction::Choose, "done");
            (
                row_of([
                    moving,
                    tick.clone(),
                    done.clone(),
                    next,
                    note.clone(),
                    decline.clone(),
                ]),
                row_of([tick, done, note, decline]),
            )
        }
        Some(_) => {
            let choose = key(QuestionnaireAction::Choose, "choose");
            (
                row_of([moving, choose.clone(), next, note.clone(), decline.clone()]),
                row_of([choose, note, decline]),
            )
        }
    };
    hint(width, &long, &short)
}

/// The keys while a note is written: both Enter and the cancel key close it, and keep it.
fn note_keys(width: usize, keymap: &Keymap) -> Line {
    let save = keymap
        .label(InputAction::Submit)
        .map(|key| format!("{key} save"));
    let close = keymap
        .label(DialogAction::Cancel)
        .map(|key| format!("{key} save"));
    hint(
        width,
        &row_of([save.clone(), newline(keymap), close.clone()]),
        &row_of([save, close]),
    )
}

/// `{key} new line`, with the key that starts a new line in text.
fn newline(keymap: &Keymap) -> Option<String> {
    keymap
        .label(InputAction::Newline)
        .map(|key| format!("{key} new line"))
}
