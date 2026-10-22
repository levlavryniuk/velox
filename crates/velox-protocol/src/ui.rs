//! What a plugin asks the user, and what it shows them: dialogs and notifications.
//!
//! A dialog is a question the user answers, cancels or lets time out; the rest (a notification,
//! a status, a widget) is shown and needs no answer. How any of it looks is the Front-end's
//! business: a Front-end with no one to ask answers every dialog as cancelled.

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
}

impl Dialog {
    /// The question the dialog asks, whatever its kind.
    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Select { title, .. }
            | Self::Confirm { title, .. }
            | Self::Input { title, .. }
            | Self::Secret { title } => title,
        }
    }
}

/// What the user answered to a [`Dialog`]; the kind of the dialog says which variant to expect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Answer {
    /// The index of the option chosen in a select.
    Selected(usize),
    /// The answer to a confirm.
    Confirmed(bool),
    /// The text entered in an input.
    Entered(String),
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
    /// The user dismissed the dialog, or nobody was there to ask. The run goes on: a plugin that
    /// guards something treats this as a refusal.
    Cancelled,
    /// The dialog's timeout ran out first.
    TimedOut,
}
