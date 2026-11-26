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

    /// Which kind of dialog this is.
    #[must_use]
    pub const fn kind(&self) -> DialogKind {
        match self {
            Self::Select { .. } => DialogKind::Select,
            Self::Confirm { .. } => DialogKind::Confirm,
            Self::Input { .. } => DialogKind::Input,
            Self::Secret { .. } => DialogKind::Secret,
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
}

impl DialogKind {
    /// Every kind there is.
    pub const ALL: [Self; 4] = [Self::Select, Self::Confirm, Self::Input, Self::Secret];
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
