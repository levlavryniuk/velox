//! The arguments the model calls `ask_user_question` with.
//!
//! Every doc comment on a field here is read by the model, as the field's description in the
//! schema, so each is one line, and the types themselves carry none.

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{Choice, Question};

// What the model asks. The limits are in the schema, so a call that breaks them never reaches
// the plugin; the field docs say them again because models overlook schema keywords.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
    /// The questions to ask, 1 to 4, shown one per tab.
    #[schemars(length(min = 1, max = 4))]
    questions: Vec<QuestionArgs>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct QuestionArgs {
    /// The full question, ending with a question mark, e.g. "Which library should format dates?". With `multi_select`, phrase it so several answers fit, e.g. "Which features should be enabled?"
    question: String,
    /// A short label for the question's tab, at most 16 characters, e.g. "Auth method".
    #[schemars(length(max = 16))]
    header: String,
    /// 2 to 4 choices. They exclude each other unless `multi_select` is set. A row for typing an answer is added automatically.
    #[schemars(length(min = 2, max = 4))]
    options: Vec<OptionArgs>,
    /// Let the user pick several options. Defaults to false.
    #[serde(default)]
    multi_select: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OptionArgs {
    /// What the user picks: 1 to 5 words, at most 60 characters. It comes back exactly as written.
    #[schemars(length(max = 60))]
    label: String,
    /// What choosing this option means: its effect or its trade-offs.
    description: String,
    /// Markdown shown while this option is highlighted: code, a config, an ASCII mockup. Single-select questions only.
    #[serde(default)]
    preview: Option<String>,
}

impl Args {
    /// The questions as the dialog puts them, with line endings normalised: a lone carriage
    /// return is dropped and CRLF becomes LF.
    pub(crate) fn questions(&self) -> Vec<Question> {
        self.questions.iter().map(QuestionArgs::question).collect()
    }
}

impl QuestionArgs {
    fn question(&self) -> Question {
        Question {
            question: normalised(&self.question),
            header: normalised(&self.header),
            options: self.options.iter().map(OptionArgs::choice).collect(),
            multi_select: self.multi_select,
        }
    }
}

impl OptionArgs {
    fn choice(&self) -> Choice {
        Choice {
            label: normalised(&self.label),
            description: normalised(&self.description),
            preview: self.preview.as_deref().map(normalised),
        }
    }
}

/// `text` with LF as its only line ending. Dropping every carriage return does it: from CRLF
/// that leaves LF, and a lone one goes.
fn normalised(text: &str) -> String {
    text.replace('\r', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_becomes_lf_and_a_lone_carriage_return_is_dropped() {
        assert_eq!(normalised("a\r\nb\rc\n"), "a\nbc\n");
    }
}
