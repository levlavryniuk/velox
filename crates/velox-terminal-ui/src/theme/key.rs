//! What a theme colours: a role, the terminal's background or the card surface. Every one is a
//! key of `theme.toml`'s `[colors]` table.

use velox_protocol::Role;

/// Something a theme gives a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Role(Role),
    /// The terminal's background.
    Background,
    /// What the cards are filled with; `default` is no fill.
    Surface,
}

impl Key {
    /// Every key, in the order the documentation lists them. Every bundled theme gives each of
    /// them a colour.
    pub(crate) const ALL: [Self; 9] = [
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
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_its_own_name_and_is_found_by_it() {
        for key in Key::ALL {
            assert_eq!(Key::named(key.name()), Some(key));
        }
        assert_eq!(Key::named("bogus"), None);
    }
}
