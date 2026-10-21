//! How a dialog ended, as the plugin that asked it sees it.

/// The user's answer to a dialog, or the reason there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply<T> {
    /// The user answered.
    Answered(T),
    /// The user dismissed the dialog, or there was nobody to ask. A plugin that guards something
    /// treats this as a refusal.
    Cancelled,
    /// The timeout ran out before the user answered.
    TimedOut,
}

impl<T> Reply<T> {
    /// The answer, if there is one: what a plugin that treats a cancel and a timeout alike
    /// matches on.
    #[must_use]
    pub fn answered(self) -> Option<T> {
        match self {
            Self::Answered(value) => Some(value),
            Self::Cancelled | Self::TimedOut => None,
        }
    }
}
