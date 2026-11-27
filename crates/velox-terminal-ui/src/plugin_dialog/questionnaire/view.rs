//! How a questionnaire looks: the tab strip (a single question has its header as a title
//! instead), then the question and its rows or, on the Submit tab, the review, and last the keys
//! for what is on show.
//!
//! A row reads `▸ 1. Label`, with `[x]` before the label on a multi-select question, and what
//! the option means hanging under the label. The last row is "Type something.", which is the
//! editor while the cursor is on it.

use unicode_width::UnicodeWidthStr;

use super::{Answering, Questionnaire, tabs};
use crate::editor::PAD;
use crate::footer::truncate;
use crate::geometry::Cursor;
use crate::keymap::{DialogAction, InputAction, Keymap, QuestionnaireAction};
use crate::picker::{GUTTER, View, row_of, title_line};
use crate::plugin_dialog::hint;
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

pub(super) fn view(
    questionnaire: &Questionnaire,
    width: usize,
    note: &str,
    keymap: &Keymap,
) -> View {
    let top = match questionnaire.current() {
        Some(question) if questionnaire.is_single() => {
            title_line(&question.question.header, &[note])
        }
        _ => tabs::strip(questionnaire, width, note),
    };
    let mut rows = vec![top, Line::rule(width)];
    let cursor = match questionnaire.current() {
        Some(question) => question_rows(question, width, &mut rows),
        None => review_rows(questionnaire, width, &mut rows),
    };
    rows.push(Line::blank());
    rows.push(keys(questionnaire, width, keymap));
    View {
        rows,
        cursor_row: cursor.row,
        cursor_col: cursor.col,
    }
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

/// Adds the question and its rows to `rows`; where the cursor goes among them.
fn question_rows(question: &Answering, width: usize, rows: &mut Vec<Line>) -> Cursor {
    let multi_select = question.question.multi_select;
    for (index, line) in question.question.question.lines().enumerate() {
        let mut spans = vec![
            Span::new(GUTTER, Style::PLAIN),
            Span::new(line, Style::PLAIN),
        ];
        if multi_select && index == 0 {
            spans.push(Span::new("  pick any", Style::of(Role::Dim)));
        }
        let line = Line::new(spans).with_hang(vec![Span::new(GUTTER, Style::PLAIN)]);
        rows.extend(wrap(&line, width));
    }
    rows.push(Line::blank());
    let label_col = indent(multi_select);
    let mut cursor = Cursor {
        row: 0,
        col: label_col,
    };
    for index in 0..question.question.options.len() {
        if index == question.cursor {
            cursor.row = rows.len();
        }
        rows.extend(option_rows(question, index, width));
    }
    typed_rows(question, width, rows).unwrap_or(cursor)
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

/// Adds the review of the Submit tab to `rows`: each question's answer, which ones go back
/// unanswered, and the one row to submit with. Where the cursor goes.
fn review_rows(questionnaire: &Questionnaire, width: usize, rows: &mut Vec<Line>) -> Cursor {
    rows.push(Line::styled(
        &format!("{GUTTER}Review your answers"),
        Style::PLAIN.bold(),
    ));
    rows.push(Line::blank());
    let headers: Vec<String> = questionnaire
        .questions
        .iter()
        .map(|question| tabs::header(&question.question.header))
        .collect();
    let header_width = headers.iter().map(|header| header.width()).max();
    let header_width = header_width.unwrap_or_default();
    for (question, header) in questionnaire.questions.iter().zip(&headers) {
        let pad = " ".repeat(header_width - header.width() + 3);
        let lead = format!("{GUTTER}  {header}{pad}");
        let room = width.saturating_sub(lead.width());
        let answer = match summary(question) {
            Some(summary) => Span::new(&truncate(&summary, room), Style::PLAIN),
            None => Span::new("unanswered", Style::of(Role::Warning)),
        };
        rows.push(Line::new(vec![Span::new(&lead, Style::PLAIN), answer]));
    }
    rows.push(Line::blank());
    let blanks: Vec<&str> = questionnaire
        .questions
        .iter()
        .zip(&headers)
        .filter(|(question, _)| !question.is_answered())
        .map(|(_, header)| header.as_str())
        .collect();
    if let Some(warning) = unanswered(&blanks) {
        let line = Line::styled(&format!("{GUTTER}{warning}"), Style::of(Role::Warning));
        rows.extend(wrap(
            &line.with_hang(vec![Span::new(GUTTER, Style::PLAIN)]),
            width,
        ));
        rows.push(Line::blank());
    }
    let cursor = Cursor {
        row: rows.len(),
        col: GUTTER.len() + MARKER_WIDTH,
    };
    rows.push(Line::new(vec![
        Span::new(GUTTER, Style::PLAIN),
        Span::new("▸ ", Style::part(Part::Pointer)),
        Span::new("Submit answers", Style::of(Role::Accent)),
    ]));
    cursor
}

/// A question's answer as the review reads it, `Auth, Audit log; typed: rate limits`; `None`
/// while it has none.
fn summary(question: &Answering) -> Option<String> {
    let labels: Vec<&str> = question.chosen_labels().collect();
    let chosen = (!labels.is_empty()).then(|| labels.join(", "));
    let typed = question
        .typed_text()
        .map(|text| format!("typed: {}", first_line(&text)));
    let parts: Vec<String> = [chosen, typed].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The first line of `text`, with `…` when there is more.
fn first_line(text: &str) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{first}…")
    } else {
        first.to_owned()
    }
}

/// The sentence that names the questions that go back unanswered, `A, B and C go back
/// unanswered.`; `None` when there are none.
fn unanswered(headers: &[&str]) -> Option<String> {
    let (last, rest) = headers.split_last()?;
    if rest.is_empty() {
        return Some(format!("{last} goes back unanswered."));
    }
    Some(format!(
        "{} and {last} go back unanswered.",
        rest.join(", ")
    ))
}

/// The keys for what is on show, as the keymap has them: browsing a question, ticking on a
/// multi-select one, writing an answer, or the Submit tab. A single question has no tabs.
fn keys(questionnaire: &Questionnaire, width: usize, keymap: &Keymap) -> Line {
    let key = |action: QuestionnaireAction, what: &str| {
        keymap.label(action).map(|key| format!("{key} {what}"))
    };
    let decline = keymap
        .label(DialogAction::Cancel)
        .map(|key| format!("{key} decline"));
    let next = key(QuestionnaireAction::NextTab, "next").filter(|_| !questionnaire.is_single());
    let moving = keymap
        .label_pair(QuestionnaireAction::Up, QuestionnaireAction::Down)
        .map(|keys| format!("{keys} move"));
    let (long, short) = match questionnaire.current() {
        None => {
            let submit = key(QuestionnaireAction::Choose, "submit");
            let back = key(QuestionnaireAction::PrevTab, "back");
            (
                row_of([submit.clone(), back, decline.clone()]),
                row_of([submit, decline]),
            )
        }
        Some(question) if question.is_writing() => {
            let answer = keymap
                .label(InputAction::Submit)
                .map(|key| format!("{key} answer"));
            let newline = keymap
                .label(InputAction::Newline)
                .map(|key| format!("{key} new line"));
            (
                row_of([answer.clone(), newline, moving, decline.clone()]),
                row_of([answer, decline]),
            )
        }
        Some(question) if question.question.multi_select => {
            let tick = key(QuestionnaireAction::Toggle, "tick");
            let done = key(QuestionnaireAction::Choose, "done");
            (
                row_of([moving, tick.clone(), done.clone(), next, decline.clone()]),
                row_of([tick, done, decline]),
            )
        }
        Some(_) => {
            let choose = key(QuestionnaireAction::Choose, "choose");
            (
                row_of([moving, choose.clone(), next, decline.clone()]),
                row_of([choose, decline]),
            )
        }
    };
    hint(width, &long, &short)
}
