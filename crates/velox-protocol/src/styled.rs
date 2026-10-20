//! Styled text: what a plugin sends the Front-end to show, as lines of spans.
//!
//! A span says what its text *means* (its [`Role`]) and nothing about colour: the Front-end maps
//! roles to the terminal's own palette. There are no raw colours and no escape sequences, and a
//! Front-end strips control characters from the text. Lines are logical: they carry no width,
//! and the Front-end wraps them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a span means.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The default foreground.
    #[default]
    Text,
    /// Draws the eye: headings, names, keywords.
    Accent,
    /// Secondary information.
    Muted,
    /// Barely there: comments, context around something that matters more.
    Dim,
    /// Something went well, or was added.
    Success,
    /// Needs attention.
    Warning,
    /// Something failed, or was removed.
    Error,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_text(role: &Role) -> bool {
    *role == Role::Text
}

/// A run of text in one style.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the modifiers are independent flags, and on the wire they are plain booleans"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StyledSpan {
    /// The text. It holds no line break: end the line instead.
    pub text: String,
    /// What the text means.
    #[serde(default, skip_serializing_if = "is_text")]
    pub role: Role,
    /// Bold.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    /// Italic.
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    /// Underlined.
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    /// Struck through.
    #[serde(default, skip_serializing_if = "is_false")]
    pub strikethrough: bool,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_false(flag: &bool) -> bool {
    !*flag
}

impl StyledSpan {
    /// A span of `text` in the default style.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// The same span with `role`.
    #[must_use]
    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    /// The same span, bold.
    #[must_use]
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    /// The same span, italic.
    #[must_use]
    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    /// The same span, underlined.
    #[must_use]
    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    /// The same span, struck through.
    #[must_use]
    pub fn strikethrough(mut self) -> Self {
        self.strikethrough = true;
        self
    }
}

/// One logical line: spans, which the Front-end wraps to its width.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StyledLine {
    /// The spans, left to right.
    pub spans: Vec<StyledSpan>,
}

impl StyledLine {
    /// A line of one span of `text` in the default style.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self::from(vec![StyledSpan::new(text)])
    }

    /// A line of one span of `text` with `role`.
    #[must_use]
    pub fn with_role(role: Role, text: impl Into<String>) -> Self {
        Self::from(vec![StyledSpan::new(text).role(role)])
    }
}

impl From<Vec<StyledSpan>> for StyledLine {
    fn from(spans: Vec<StyledSpan>) -> Self {
        Self { spans }
    }
}
