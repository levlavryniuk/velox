//! What a theme colours: a role, a named part of the TUI, the terminal's background or the card
//! surface. Every one is a key of `theme.toml`'s `[colors]` table.

use velox_protocol::Role;

/// A named piece of the TUI that a theme colours on its own. Until it does, it takes the colour of
/// its [fallback](Part::fallback) role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// What the user's own message and a picker's filter begin with.
    Prompt,
    /// Marks the row a picker's cursor is on.
    Pointer,
    /// Rules and the separators between things.
    Border,
    CodeComment,
    CodeString,
    CodeConstant,
    CodeKeyword,
}

impl Part {
    pub(super) const ALL: [Self; 7] = [
        Self::Prompt,
        Self::Pointer,
        Self::Border,
        Self::CodeComment,
        Self::CodeString,
        Self::CodeConstant,
        Self::CodeKeyword,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Pointer => "pointer",
            Self::Border => "border",
            Self::CodeComment => "code_comment",
            Self::CodeString => "code_string",
            Self::CodeConstant => "code_constant",
            Self::CodeKeyword => "code_keyword",
        }
    }

    /// The role whose colour this part has until the theme sets one.
    pub(crate) const fn fallback(self) -> Role {
        match self {
            Self::Prompt | Self::Pointer | Self::CodeKeyword => Role::Accent,
            Self::Border => Role::Muted,
            Self::CodeComment => Role::Dim,
            Self::CodeString => Role::Success,
            Self::CodeConstant => Role::Warning,
        }
    }
}

/// Something a theme gives a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Role(Role),
    /// The terminal's background.
    Background,
    /// What the cards are filled with; `default` is no fill.
    Surface,
    Part(Part),
}

impl Key {
    /// The keys every bundled theme gives a colour: the others have a fallback.
    pub(crate) const REQUIRED: [Self; 9] = [
        Self::Role(Role::Text),
        Self::Role(Role::Accent),
        Self::Role(Role::Muted),
        Self::Role(Role::Dim),
        Self::Role(Role::Success),
        Self::Role(Role::Warning),
        Self::Role(Role::Error),
        Self::Background,
        Self::Surface,
    ];

    /// Every key, in the order the documentation lists them.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::REQUIRED.into_iter().chain(Part::ALL.map(Self::Part))
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Role(Role::Text) => "text",
            Self::Role(Role::Accent) => "accent",
            Self::Role(Role::Muted) => "muted",
            Self::Role(Role::Dim) => "dim",
            Self::Role(Role::Success) => "success",
            Self::Role(Role::Warning) => "warning",
            Self::Role(Role::Error) => "error",
            Self::Background => "background",
            Self::Surface => "surface",
            Self::Part(part) => part.name(),
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::all().find(|key| key.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_its_own_name_and_is_found_by_it() {
        let names: Vec<&str> = Key::all().map(Key::name).collect();

        assert_eq!(names.len(), 16);
        for key in Key::all() {
            assert_eq!(Key::named(key.name()), Some(key));
        }
        assert_eq!(Key::named("bogus"), None);
    }
}
