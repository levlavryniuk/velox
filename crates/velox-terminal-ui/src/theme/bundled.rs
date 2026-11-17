//! The themes that ship inside velox.
//!
//! Every bundled theme gives a colour to each of the nine required keys: the seven roles, the
//! background and the card surface. The named parts take their role's colour until a user sets
//! them.

use velox_protocol::Role;

use super::colour::Colour;
use super::key::Key;

/// The colours a bundled theme has to give.
#[derive(Debug)]
pub(super) struct Base {
    text: Colour,
    accent: Colour,
    muted: Colour,
    dim: Colour,
    success: Colour,
    warning: Colour,
    error: Colour,
    background: Colour,
    surface: Colour,
}

impl Base {
    /// Each required key with the colour this theme gives it.
    pub(super) fn colours(&self) -> [(Key, Colour); 9] {
        [
            (Key::Role(Role::Text), self.text),
            (Key::Role(Role::Accent), self.accent),
            (Key::Role(Role::Muted), self.muted),
            (Key::Role(Role::Dim), self.dim),
            (Key::Role(Role::Success), self.success),
            (Key::Role(Role::Warning), self.warning),
            (Key::Role(Role::Error), self.error),
            (Key::Background, self.background),
            (Key::Surface, self.surface),
        ]
    }
}

/// One bundled theme.
#[derive(Debug)]
pub(super) struct Bundled {
    /// What `extends` pins: the family and the variant.
    pub(super) id: &'static str,
    /// The theme family it belongs to, which `extends` may name to leave the variant open.
    pub(super) family: &'static str,
    pub(super) base: Base,
}

/// Catppuccin Mocha, from the Catppuccin palette (MIT licence, © Catppuccin):
/// <https://github.com/catppuccin/catppuccin>. `accent` is Mauve, `muted` Subtext 0, `dim`
/// Overlay 1, `background` Base and `surface` Surface 0.
pub(super) const CATPPUCCIN_MOCHA: Bundled = Bundled {
    id: "catppuccin-mocha",
    family: "catppuccin",
    base: Base {
        text: Colour::Rgb(0xcd, 0xd6, 0xf4),
        accent: Colour::Rgb(0xcb, 0xa6, 0xf7),
        muted: Colour::Rgb(0xa6, 0xad, 0xc8),
        dim: Colour::Rgb(0x7f, 0x84, 0x9c),
        success: Colour::Rgb(0xa6, 0xe3, 0xa1),
        warning: Colour::Rgb(0xf9, 0xe2, 0xaf),
        error: Colour::Rgb(0xf3, 0x8b, 0xa8),
        background: Colour::Rgb(0x1e, 0x1e, 0x2e),
        surface: Colour::Rgb(0x31, 0x32, 0x44),
    },
};

/// The theme used when the user names none.
pub(super) const DEFAULT: &Bundled = &CATPPUCCIN_MOCHA;

const ALL: [&Bundled; 1] = [&CATPPUCCIN_MOCHA];

/// The bundled theme `name` is the id of, or the first of the family it names.
pub(super) fn find(name: &str) -> Option<&'static Bundled> {
    ALL.into_iter()
        .find(|theme| theme.id == name)
        .or_else(|| ALL.into_iter().find(|theme| theme.family == name))
}

/// What `extends` may name: each family and each variant.
pub(super) fn names() -> Vec<&'static str> {
    let mut names = Vec::new();
    for theme in ALL {
        for name in [theme.family, theme.id] {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundled_theme_is_found_by_its_variant_and_by_its_family() {
        assert_eq!(
            find("catppuccin-mocha").map(|theme| theme.id),
            Some("catppuccin-mocha")
        );
        assert_eq!(
            find("catppuccin").map(|theme| theme.id),
            Some("catppuccin-mocha")
        );
        assert!(find("nord").is_none());
    }

    #[test]
    fn the_names_extends_may_use_are_each_family_and_variant_once() {
        assert_eq!(names(), ["catppuccin", "catppuccin-mocha"]);
    }

    #[test]
    fn every_bundled_theme_colours_every_required_key() {
        for theme in ALL {
            let keys: Vec<Key> = theme.base.colours().map(|(key, _)| key).to_vec();

            assert_eq!(keys, Key::REQUIRED, "{}", theme.id);
        }
    }
}
