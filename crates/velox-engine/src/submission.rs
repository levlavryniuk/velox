//! A message on its way to the model, and the model choice that travels with it.
//!
//! A model change follows a message: the Core never switches model on its own authority, only
//! when a run takes a message that asks for one. That is how a choice made while a run streams
//! cannot change the model halfway through the run.

use velox_protocol::{InputSource, ModelSelection, TextWithImages, ThinkingLevel};

use crate::config::{ModelRef, Selection};

/// What the user submits: the message, and the selection they had staged for it, if any.
///
/// A run adopts the selection as its working selection when it takes the message. Without one the
/// message continues with the working selection, whatever it is by then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    /// The message, before a `/skill-name` is expanded: its text and the images its tokens
    /// stand for.
    pub message: TextWithImages,
    /// The user's staged selection, as it was when they submitted.
    pub selection: Option<Selection>,
}

impl Submission {
    /// `message`, continuing with the working selection.
    #[must_use]
    pub fn new(message: impl Into<TextWithImages>) -> Self {
        Self {
            message: message.into(),
            selection: None,
        }
    }

    /// The same message, asking the run to continue with `selection` once it takes it.
    #[must_use]
    pub fn with_selection(mut self, selection: Selection) -> Self {
        self.selection = Some(selection);
        self
    }
}

impl From<&str> for Submission {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Submission {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

/// The model a message asks the run to continue with, and the level when it names one; without a
/// level, the one in use when the message is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) model: ModelRef,
    pub(crate) level: Option<ThinkingLevel>,
}

impl From<Selection> for Choice {
    fn from(selection: Selection) -> Self {
        Self {
            model: selection.model,
            level: Some(selection.level),
        }
    }
}

impl From<ModelSelection> for Choice {
    fn from(selection: ModelSelection) -> Self {
        Self {
            model: ModelRef {
                provider: selection.provider,
                model: selection.model,
            },
            level: selection.thinking,
        }
    }
}

/// A message on its way in, who produced it, and the choice it carries: what a run starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Incoming {
    pub(crate) message: TextWithImages,
    pub(crate) source: InputSource,
    pub(crate) choice: Option<Choice>,
}
