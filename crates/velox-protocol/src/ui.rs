//! What a plugin asks the user, and what it shows them: dialogs and notifications.
//!
//! A dialog is a question the user answers, cancels or lets time out; the rest (a notification,
//! a status, a widget) is shown and needs no answer. How any of it looks is the Front-end's
//! business. Dialogs come in a closed set of kinds, and each Front-end draws some of them: a
//! dialog no Front-end draws comes back [`NotShown`](DialogOutcome::NotShown).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How much a notification matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotifyLevel {
    /// Something the user may want to know.
    Info,
    /// Something that needs attention.
    Warning,
    /// Something failed.
    Error,
}

/// What a provider tells the user while a login is under way, tagged by `type`.
///
/// The Front-end shows it as lines in the conversation; a graphical one may do more with it, such
/// as open the browser at an [`AuthUrl`](Self::AuthUrl).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginNotice {
    /// A page the user has to visit to sign in.
    AuthUrl {
        /// Where to go.
        url: String,
        /// What to do there, such as which account to pick.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    /// A code to enter on a page, for a login that has no browser to come back to.
    DeviceCode {
        /// The page to enter the code on.
        url: String,
        /// The code to enter.
        code: String,
    },
    /// How the login is getting on, such as that tokens are being exchanged.
    Progress {
        /// What is happening.
        message: String,
    },
}

/// A question to put to the user, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Dialog {
    /// Choose one of `options`; the user can narrow a long list by typing. Answered with the
    /// index of the option chosen.
    Select {
        /// What is being chosen.
        title: String,
        /// The choices, as the user reads them.
        options: Vec<String>,
    },
    /// Yes or no. Answered with a boolean.
    Confirm {
        /// The question.
        title: String,
        /// More to read before answering, such as what exactly will happen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// Free text. Answered with what was typed; a user with nothing to type dismisses the dialog.
    Input {
        /// What is being asked for.
        title: String,
        /// Shown while nothing is typed, to hint at what is expected.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
    },
    /// Free text that is not to be read over a shoulder, such as an API key: what is typed is
    /// masked and never echoed. Answered like an input.
    Secret {
        /// What is being asked for.
        title: String,
    },
    /// Several questions at once, shown together: each is answered by choosing among its
    /// options or by typing an answer, and may carry a note. The user can leave questions blank,
    /// note something on the whole, or close it without answering. Answered with
    /// [`Answer::Questionnaire`].
    Questionnaire {
        /// The questions, in the order they are shown.
        questions: Vec<Question>,
    },
}

/// One question of a [`Dialog::Questionnaire`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Question {
    /// The full question.
    pub question: String,
    /// A short label that tells the question apart from the others, such as on a tab.
    pub header: String,
    /// What the user can choose. They exclude each other unless `multi_select` is set; the
    /// Front-end adds a way to type an answer instead.
    pub options: Vec<Choice>,
    /// Whether the user can choose several options.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
}

/// One of the options a [`Question`] offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Choice {
    /// What the user picks, and what the answer names it by.
    pub label: String,
    /// What choosing it means.
    pub description: String,
    /// Markdown to show while the option is highlighted, such as code to compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

impl Dialog {
    /// The question the dialog asks, whatever its kind: for a questionnaire, its first question.
    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Select { title, .. }
            | Self::Confirm { title, .. }
            | Self::Input { title, .. }
            | Self::Secret { title } => title,
            Self::Questionnaire { questions } => questions
                .first()
                .map_or("", |question| question.question.as_str()),
        }
    }

    /// Which kind of dialog this is.
    #[must_use]
    pub const fn kind(&self) -> DialogKind {
        match self {
            Self::Select { .. } => DialogKind::Select,
            Self::Confirm { .. } => DialogKind::Confirm,
            Self::Input { .. } => DialogKind::Input,
            Self::Secret { .. } => DialogKind::Secret,
            Self::Questionnaire { .. } => DialogKind::Questionnaire,
        }
    }
}

/// The kinds of [`Dialog`], without what they ask: what a Front-end says it draws, and what a
/// tool says it opens in its `asks`.
///
/// A new kind is a minor protocol version. A Core that does not know a kind refuses a tool that
/// asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DialogKind {
    /// [`Dialog::Select`].
    Select,
    /// [`Dialog::Confirm`].
    Confirm,
    /// [`Dialog::Input`].
    Input,
    /// [`Dialog::Secret`].
    Secret,
    /// [`Dialog::Questionnaire`], since protocol 6.1.
    Questionnaire,
}

impl DialogKind {
    /// Every kind there is.
    pub const ALL: [Self; 5] = [
        Self::Select,
        Self::Confirm,
        Self::Input,
        Self::Secret,
        Self::Questionnaire,
    ];
}

/// What the user answered to a [`Dialog`], tagged by the `kind` of the dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Answer {
    /// The option chosen in a select.
    Select {
        /// Its index in the dialog's options.
        index: usize,
    },
    /// The answer to a confirm.
    Confirm {
        /// Whether the user said yes.
        confirmed: bool,
    },
    /// The text entered in an input.
    Input {
        /// What was typed.
        text: String,
    },
    /// The text entered in a secret.
    Secret {
        /// What was typed.
        text: String,
    },
    /// What was answered to a questionnaire.
    Questionnaire(QuestionnaireAnswer),
}

/// The answers to a [`Dialog::Questionnaire`] the user submitted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QuestionnaireAnswer {
    /// One answer per question, in the order of the questions.
    pub answers: Vec<QuestionAnswer>,
    /// The user's note on the whole questionnaire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The answer to one [`Question`]; nothing set (`{}` on the wire) is a question left blank.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QuestionAnswer {
    /// The labels of the options chosen. A question that is not `multi_select` has this or
    /// `typed`, never both.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// What the user typed as their own answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    /// The user's note on the question, which is no answer to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// How a dialog ended, tagged by `outcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum DialogOutcome {
    /// The user answered.
    Answered {
        /// What they answered.
        value: Answer,
    },
    /// The user dismissed the dialog, or the Front-end went away while it was on screen. The run
    /// goes on: a plugin that guards something treats this as a refusal.
    Cancelled,
    /// The dialog never reached the screen: no Front-end draws its kind, or the Front-end went
    /// away while it was still waiting its turn. The user never saw it, so this is no refusal of
    /// theirs, though a plugin that guards something still treats it as one.
    NotShown,
    /// The dialog's timeout ran out first.
    TimedOut,
}
