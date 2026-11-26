//! How a call reads in the conversation: the headers it asks about, then one line per question
//! with what the user answered.

use unicode_width::UnicodeWidthStr;
use velox_sdk::{Question, QuestionAnswer, Role, StyledLine, StyledSpan, ToolResult};

use crate::ask::NAME;
use crate::reply::{Details, Outcome, answers_by_question, given, is_blank};

/// What heads the line of the note on the whole questionnaire.
const NOTE: &str = "Note";

/// The tool's name, then the questions' headers.
pub(crate) fn header(questions: &[Question]) -> Vec<StyledLine> {
    let headers: Vec<&str> = questions
        .iter()
        .map(|question| question.header.as_str())
        .collect();
    vec![StyledLine::from(vec![
        StyledSpan::new(NAME).role(Role::Accent).bold(),
        StyledSpan::new(format!(" {}", headers.join(" · "))).role(Role::Muted),
    ])]
}

/// What the user answered to `questions`, as `result` says. `None` for an error, which reads
/// as its text.
pub(crate) fn body(questions: &[Question], result: &ToolResult) -> Option<Vec<StyledLine>> {
    if result.is_error {
        return None;
    }
    let details: Details = serde_json::from_value(result.details.clone()).ok()?;
    Some(match details.outcome {
        Outcome::Declined => vec![StyledLine::with_role(Role::Warning, "Declined")],
        Outcome::Answered => answer_lines(questions, &details),
    })
}

/// A line per question, and one for the note on the whole questionnaire, with the headers in a
/// column: at most five lines, which the card shows without cutting.
fn answer_lines(questions: &[Question], details: &Details) -> Vec<StyledLine> {
    let note = given(details.answer.note.as_ref());
    let column = questions
        .iter()
        .map(|question| question.header.width())
        .chain(note.map(|_| NOTE.width()))
        .max()
        .unwrap_or_default();
    let mut lines: Vec<StyledLine> = answers_by_question(questions, &details.answer)
        .map(|(question, answer)| {
            let mut spans = vec![headed(&question.header, column)];
            spans.extend(answer_spans(answer));
            if let Some(note) = given(answer.note.as_ref()) {
                spans.push(
                    StyledSpan::new(format!(" · note: {}", first_line(note))).role(Role::Muted),
                );
            }
            StyledLine::from(spans)
        })
        .collect();
    if let Some(note) = note {
        lines.push(StyledLine::from(vec![
            headed(NOTE, column),
            StyledSpan::new(first_line(note)),
        ]));
    }
    lines
}

/// `header` padded to `column` columns, and a gap after it.
fn headed(header: &str, column: usize) -> StyledSpan {
    let padding = column.saturating_sub(header.width()) + 2;
    StyledSpan::new(format!("{header}{}", " ".repeat(padding))).role(Role::Muted)
}

/// The labels chosen and the text typed, or `unanswered`.
fn answer_spans(answer: &QuestionAnswer) -> Vec<StyledSpan> {
    if is_blank(answer) {
        return vec![StyledSpan::new("unanswered").role(Role::Warning)];
    }
    let labels = answer.selected.iter().map(|label| first_line(label));
    let typed = given(answer.typed.as_ref()).map(|typed| format!("“{}”", first_line(typed)));
    let parts: Vec<String> = labels.chain(typed).collect();
    vec![StyledSpan::new(parts.join(", "))]
}

/// The first line of `text`, with `…` when there is more.
fn first_line(text: &str) -> String {
    let text = text.trim();
    match text.split_once('\n') {
        Some((first, _)) => format!("{}…", first.trim_end()),
        None => text.to_owned(),
    }
}
