//! What the schema can't say about a call: the rules the questions must keep before they are
//! put to the user.

use std::fmt;

use velox_sdk::Question;

/// Labels the model may not use: the dialog adds its own row for typing an answer, and models
/// are used to offering "Other". Matched without case, after trimming.
const RESERVED_LABELS: [&str; 2] = ["Other", "Type something."];

/// A rule the questions break. Questions and options are counted from 1, as the model reads
/// them in the message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Invalid {
    /// Question `number` asks what question `first` already asks.
    DuplicateQuestion {
        number: usize,
        first: usize,
        question: String,
    },
    /// An option is labelled as one of the [`RESERVED_LABELS`].
    ReservedLabel { at: At, label: String },
    /// Option `at.option` has the label of option `first` of the same question.
    DuplicateLabel { at: At, first: usize, label: String },
    /// An option of a multi-select question has a preview.
    PreviewOnMultiSelect { at: At, label: String },
}

/// Where an option is: question `number`, which asks `question`, and its option `option`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct At {
    number: usize,
    question: String,
    option: usize,
}

/// The first rule `questions` break, question by question and option by option.
pub(crate) fn validate(questions: &[Question]) -> Result<(), Invalid> {
    for (index, question) in questions.iter().enumerate() {
        let number = index + 1;
        let earlier = questions
            .iter()
            .take(index)
            .map(|asked| asked.question.as_str());
        if let Some(first) = first_match(earlier, &question.question) {
            return Err(Invalid::DuplicateQuestion {
                number,
                first,
                question: question.question.clone(),
            });
        }
        validate_options(number, question)?;
    }
    Ok(())
}

fn validate_options(number: usize, question: &Question) -> Result<(), Invalid> {
    for (index, choice) in question.options.iter().enumerate() {
        let at = At {
            number,
            question: question.question.clone(),
            option: index + 1,
        };
        let label = choice.label.clone();
        if is_reserved(&choice.label) {
            return Err(Invalid::ReservedLabel { at, label });
        }
        let earlier = question
            .options
            .iter()
            .take(index)
            .map(|option| option.label.as_str());
        if let Some(first) = first_match(earlier, &choice.label) {
            return Err(Invalid::DuplicateLabel { at, first, label });
        }
        if question.multi_select && choice.preview.is_some() {
            return Err(Invalid::PreviewOnMultiSelect { at, label });
        }
    }
    Ok(())
}

/// The number, from 1, of the first of `texts` that reads as `text` once both are trimmed.
fn first_match<'a>(mut texts: impl Iterator<Item = &'a str>, text: &str) -> Option<usize> {
    texts
        .position(|earlier| earlier.trim() == text.trim())
        .map(|index| index + 1)
}

fn is_reserved(label: &str) -> bool {
    let label = label.trim().to_lowercase();
    RESERVED_LABELS
        .iter()
        .any(|reserved| reserved.to_lowercase() == label)
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            number,
            question,
            option,
        } = self;
        write!(f, "Question {number} (\"{question}\"), option {option}")
    }
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateQuestion {
                number,
                first,
                question,
            } => write!(
                f,
                "Question {number} (\"{question}\") repeats question {first}. Ask each question \
                 once."
            ),
            Self::ReservedLabel { at, label } => write!(
                f,
                "{at}: the label \"{label}\" is reserved, because every question already gets a \
                 row for typing an answer. Leave the option out."
            ),
            Self::DuplicateLabel { at, first, label } => write!(
                f,
                "{at}: the label \"{label}\" repeats option {first}. Give each option its own \
                 label."
            ),
            Self::PreviewOnMultiSelect { at, label } => write!(
                f,
                "{at} (\"{label}\"): previews are allowed on single-select questions only. Drop \
                 the preview, or make the question single-select."
            ),
        }
    }
}

impl std::error::Error for Invalid {}

#[cfg(test)]
mod tests {
    use velox_sdk::Choice;

    use super::*;

    fn choice(label: &str) -> Choice {
        Choice {
            label: label.to_owned(),
            description: "What it means.".to_owned(),
            preview: None,
        }
    }

    fn question(text: &str, labels: &[&str]) -> Question {
        Question {
            question: text.to_owned(),
            header: "Header".to_owned(),
            options: labels.iter().map(|label| choice(label)).collect(),
            multi_select: false,
        }
    }

    fn reserved_at(label: &str) -> Invalid {
        Invalid::ReservedLabel {
            at: At {
                number: 1,
                question: "Which?".to_owned(),
                option: 2,
            },
            label: label.to_owned(),
        }
    }

    #[test]
    fn a_reserved_label_is_caught_in_any_case_and_with_spaces_around_it() {
        for label in [
            "Other",
            "other",
            "  OTHER ",
            "Type something.",
            "type SOMETHING.",
        ] {
            let questions = [question("Which?", &["Postgres", label])];

            assert_eq!(validate(&questions), Err(reserved_at(label)), "{label:?}");
        }
    }

    #[test]
    fn a_label_that_only_contains_a_reserved_word_is_fine() {
        let questions = [question("Which?", &["Other people", "Type something else"])];

        assert_eq!(validate(&questions), Ok(()));
    }

    #[test]
    fn a_reserved_label_is_reported_before_it_repeats_another() {
        let questions = [question("Which?", &["Other", "Other"])];

        assert!(matches!(
            validate(&questions),
            Err(Invalid::ReservedLabel { .. })
        ));
    }

    #[test]
    fn repeats_are_compared_trimmed() {
        let questions = [
            question("Which?", &["A", "B"]),
            question(" Which? ", &["A", "B"]),
        ];
        let labels = [question("Which?", &["Auth", "Auth "])];

        assert!(matches!(
            validate(&questions),
            Err(Invalid::DuplicateQuestion {
                number: 2,
                first: 1,
                ..
            })
        ));
        assert!(matches!(
            validate(&labels),
            Err(Invalid::DuplicateLabel { first: 1, .. })
        ));
    }

    #[test]
    fn the_same_label_in_two_questions_is_fine() {
        let questions = [question("One?", &["A", "B"]), question("Two?", &["A", "B"])];

        assert_eq!(validate(&questions), Ok(()));
    }
}
