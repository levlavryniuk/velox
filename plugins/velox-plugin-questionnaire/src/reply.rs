//! What the model reads once the user is done with the questions, and the details the card is
//! drawn from.

use serde::{Deserialize, Serialize};
use velox_sdk::{Question, QuestionAnswer, QuestionnaireAnswer, ToolOutput};

/// What the model reads when the user declines. It is no error: the run goes on.
pub(crate) const DECLINED: &str = "User declined to answer your questions. Don't ask them again; \
carry on without the answers, or stop and say what you need if you can't.";

/// The error the model reads when nobody saw the questions.
pub(crate) const NOT_SHOWN: &str = "The questions couldn't be shown, so nobody answered them. \
This is not a decline. Ask them in plain text in your reply instead.";

/// How a questionnaire ended, for the card; the model never sees it. `answer` holds no answers
/// when the user declined.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Details {
    pub(crate) outcome: Outcome,
    #[serde(flatten)]
    pub(crate) answer: QuestionnaireAnswer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Answered,
    Declined,
}

/// The output for what the user submitted to `questions`. A submit with nothing answered and
/// nothing noted tells the model no more than a decline, so it is one.
pub(crate) fn submitted(questions: &[Question], answer: QuestionnaireAnswer) -> ToolOutput {
    if says_nothing(&answer) {
        return declined();
    }
    ToolOutput::text(answered_text(questions, &answer)).with_details(details(Details {
        outcome: Outcome::Answered,
        answer,
    }))
}

/// The output for a user who declined to answer. Any note they wrote is not kept.
pub(crate) fn declined() -> ToolOutput {
    ToolOutput::text(DECLINED).with_details(details(Details {
        outcome: Outcome::Declined,
        answer: QuestionnaireAnswer::default(),
    }))
}

fn details(details: Details) -> serde_json::Value {
    // Strings and lists only: nothing in it can fail to become JSON.
    serde_json::to_value(details).unwrap_or_default()
}

/// Each of `questions` with its answer in `answer`; a question the answer has no entry for is
/// blank.
pub(crate) fn answers_by_question<'a>(
    questions: &'a [Question],
    answer: &'a QuestionnaireAnswer,
) -> impl Iterator<Item = (&'a Question, &'a QuestionAnswer)> {
    const BLANK: &QuestionAnswer = &QuestionAnswer {
        selected: Vec::new(),
        typed: None,
        note: None,
    };
    let answers = answer.answers.iter().chain(std::iter::repeat(BLANK));
    questions.iter().zip(answers)
}

/// `text`, unless there is nothing in it but whitespace.
pub(crate) fn given(text: Option<&String>) -> Option<&str> {
    text.map(String::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Whether the user typed nothing and chose nothing for the question.
pub(crate) fn is_blank(answer: &QuestionAnswer) -> bool {
    answer.selected.is_empty() && given(answer.typed.as_ref()).is_none()
}

fn says_nothing(answer: &QuestionnaireAnswer) -> bool {
    given(answer.note.as_ref()).is_none()
        && answer
            .answers
            .iter()
            .all(|answer| is_blank(answer) && given(answer.note.as_ref()).is_none())
}

/// One line per question, with its note under it, then the note on the whole questionnaire.
fn answered_text(questions: &[Question], answer: &QuestionnaireAnswer) -> String {
    let mut lines = vec!["User has answered your questions:".to_owned()];
    for (question, answer) in answers_by_question(questions, answer) {
        lines.push(entry(question, answer));
        if let Some(note) = given(answer.note.as_ref()) {
            lines.push(format!("  note: {}", hanging(note, "    ")));
        }
    }
    if let Some(note) = given(answer.note.as_ref()) {
        let note = hanging(note, "  ");
        lines.push(format!("Note on the whole questionnaire: {note}"));
    }
    lines.push("You can now continue with the user's answers in mind.".to_owned());
    lines.join("\n")
}

/// `- "Which features?" = "Auth", "Billing"; typed: "audit log"`, or `: unanswered`.
fn entry(question: &Question, answer: &QuestionAnswer) -> String {
    let asked = format!("- \"{}\"", hanging(&question.question, "    "));
    let labels = answer
        .selected
        .iter()
        .map(|label| format!("\"{label}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let typed =
        given(answer.typed.as_ref()).map(|typed| format!("typed: \"{}\"", hanging(typed, "    ")));
    match (labels.is_empty(), typed) {
        (true, None) => format!("{asked}: unanswered"),
        (false, None) => format!("{asked} = {labels}"),
        (true, Some(typed)) => format!("{asked} = {typed}"),
        (false, Some(typed)) => format!("{asked} = {labels}; {typed}"),
    }
}

/// `text` with every line after the first indented by `indent`, so that a line the user wrote
/// can't pass for the start of the next entry.
fn hanging(text: &str, indent: &str) -> String {
    text.trim_end().replace('\n', &format!("\n{indent}"))
}
