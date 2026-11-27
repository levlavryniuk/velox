//! The Submit tab: each question's answer and note, the note on the whole questionnaire, which
//! questions go back unanswered, and the one row to submit with.

use unicode_width::UnicodeWidthStr;

use super::scroll::Scrolling;
use super::{Answering, Questionnaire, first_line, tabs, written};
use crate::footer::truncate;
use crate::geometry::Cursor;
use crate::picker::GUTTER;
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::wrap::wrap;

/// What the row of the note on the whole questionnaire is headed.
const NOTE: &str = "Note";

/// The line over the review, which stays put while the review scrolls.
pub(super) fn heading() -> Line {
    Line::styled(&format!("{GUTTER}Review your answers"), Style::PLAIN.bold())
}

/// The review at `width` columns, with the cursor on the row to submit with.
pub(super) fn rows(questionnaire: &Questionnaire, width: usize) -> Scrolling {
    let headers: Vec<String> = questionnaire
        .questions
        .iter()
        .map(|question| tabs::header(&question.question.header))
        .collect();
    let whole_note = written(&questionnaire.note);
    let header_width = headers
        .iter()
        .map(String::as_str)
        .chain(whole_note.as_ref().map(|_| NOTE))
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or_default();
    let headed = Headed {
        header_width,
        width,
    };
    let mut rows = Vec::new();
    for (question, header) in questionnaire.questions.iter().zip(&headers) {
        rows.push(match summary(question) {
            Some(summary) => headed.row(header, &summary, Style::PLAIN),
            None => headed.row(header, "unanswered", Style::of(Role::Warning)),
        });
        if let Some(note) = written(&question.note) {
            let note = format!("note: {}", first_line(&note));
            rows.push(headed.row("", &note, Style::of(Role::Muted)));
        }
    }
    if let Some(note) = whole_note {
        rows.push(headed.row(NOTE, &first_line(&note), Style::PLAIN));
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
    let submit = rows.len();
    rows.push(Line::new(vec![
        Span::new(GUTTER, Style::PLAIN),
        Span::new("▸ ", Style::part(Part::Pointer)),
        Span::new("Submit answers", Style::of(Role::Accent)),
    ]));
    Scrolling {
        rows,
        focus: submit..submit + 1,
        cursor: Cursor {
            row: submit,
            col: GUTTER.len() + 2,
        },
    }
}

/// The review's rows of what was answered, each headed: a header, padded to the widest, and then
/// what is under it, cut to the width.
struct Headed {
    header_width: usize,
    width: usize,
}

impl Headed {
    fn row(&self, header: &str, text: &str, style: Style) -> Line {
        let pad = " ".repeat(self.header_width - header.width() + 3);
        let lead = format!("{GUTTER}  {header}{pad}");
        let room = self.width.saturating_sub(lead.width());
        Line::new(vec![
            Span::new(&lead, Style::PLAIN),
            Span::new(&truncate(text, room), style),
        ])
    }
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
