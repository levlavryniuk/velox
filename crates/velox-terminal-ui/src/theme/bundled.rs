//! The themes that ship inside velox.
//!
//! Every bundled theme gives a colour to each of the nine required keys: the seven roles, the
//! background and the card surface. The named parts take their role's colour until a user sets
//! them.
//!
//! The colours are the upstream palettes' own, which each family's comment credits with its
//! licence. How a palette's colours map to the keys is a choice: the comment on each variant says
//! which colour is `accent`, `muted` and `dim`, and anything that is not upstream's own.

use super::colour::Colour;
use super::key::Key;
use velox_protocol::Role;

/// Whether a theme is for a dark terminal or a light one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// A light foreground on a dark background.
    Dark,
    /// A dark foreground on a light background.
    Light,
}

/// The colours a bundled theme has to give.
#[derive(Debug, PartialEq, Eq)]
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

/// One bundled theme, such as Catppuccin Mocha: a variant of a family, which has a dark one and,
/// where the original has one, a light one.
#[derive(Debug, PartialEq, Eq)]
pub struct Bundled {
    /// What `extends` pins.
    pub(super) id: &'static str,
    /// What a person calls it: its family and, where the family has several, the variant.
    pub(super) label: &'static str,
    pub(super) base: Base,
}

impl Bundled {
    /// What `extends` in `theme.toml` names to pin this theme.
    #[must_use]
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// What a person calls it, such as `Catppuccin Mocha`.
    #[must_use]
    pub fn label(&self) -> &'static str {
        self.label
    }

    /// The bundled theme whose [id](Self::id) is `id`; a family is not one, for it leaves the
    /// choice of variant to the terminal.
    #[must_use]
    pub fn find(id: &str) -> Option<&'static Self> {
        variant(id)
    }
}

/// The bundled themes that share one look: a dark one and, where the original has one, a light
/// one.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Family {
    /// What `extends` names to leave the variant to the terminal's background.
    pub(super) name: &'static str,
    dark: Bundled,
    light: Option<Bundled>,
}

impl Family {
    /// The variant for a terminal of `tone`. A family with no light variant gives its dark one to
    /// a light terminal too.
    pub(super) fn variant_for(&self, tone: Tone) -> &Bundled {
        match (tone, &self.light) {
            (Tone::Light, Some(light)) => light,
            (Tone::Light | Tone::Dark, _) => &self.dark,
        }
    }

    fn variants(&self) -> impl Iterator<Item = &Bundled> {
        std::iter::once(&self.dark).chain(&self.light)
    }
}

/// What `extends` names: a whole family, whose variant follows the terminal, or one variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extends {
    Family(&'static Family),
    Variant(&'static Bundled),
}

impl Extends {
    /// The bundled theme for a terminal of `tone`; a pinned variant is itself whatever the tone.
    pub(super) fn resolve(self, tone: Tone) -> &'static Bundled {
        match self {
            Self::Family(family) => family.variant_for(tone),
            Self::Variant(variant) => variant,
        }
    }
}

/// Every bundled theme, by family.
static FAMILIES: [Family; 10] = [
    // Catppuccin palette (MIT licence, © Catppuccin): <https://github.com/catppuccin/catppuccin>.
    Family {
        name: "catppuccin",
        dark:
            // Mocha: `accent` is Mauve, `muted` Subtext 0, `dim` Overlay 1, `background` Base and
            // `surface` Surface 0.
            Bundled {
                id: "catppuccin-mocha",
                label: "Catppuccin Mocha",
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
            },
        light: Some(
            // Latte, mapped as Mocha is.
            Bundled {
                id: "catppuccin-latte",
                label: "Catppuccin Latte",
                base: Base {
                    text: Colour::Rgb(0x4c, 0x4f, 0x69),
                    accent: Colour::Rgb(0x88, 0x39, 0xef),
                    muted: Colour::Rgb(0x6c, 0x6f, 0x85),
                    dim: Colour::Rgb(0x8c, 0x8f, 0xa1),
                    success: Colour::Rgb(0x40, 0xa0, 0x2b),
                    warning: Colour::Rgb(0xdf, 0x8e, 0x1d),
                    error: Colour::Rgb(0xd2, 0x0f, 0x39),
                    background: Colour::Rgb(0xef, 0xf1, 0xf5),
                    surface: Colour::Rgb(0xcc, 0xd0, 0xda),
                },
            },
        ),
    },
    // folke's tokyonight.nvim palette (Apache-2.0 licence, © folke):
    // <https://github.com/folke/tokyonight.nvim>.
    Family {
        name: "tokyo-night",
        dark:
            // Night: `accent` is blue, `muted` fg_dark, `dim` dark5, `background` bg and `surface`
            // bg_highlight.
            Bundled {
                id: "tokyo-night-night",
                label: "Tokyo Night",
                base: Base {
                    text: Colour::Rgb(0xc0, 0xca, 0xf5),
                    accent: Colour::Rgb(0x7a, 0xa2, 0xf7),
                    muted: Colour::Rgb(0xa9, 0xb1, 0xd6),
                    dim: Colour::Rgb(0x73, 0x7a, 0xa2),
                    success: Colour::Rgb(0x9e, 0xce, 0x6a),
                    warning: Colour::Rgb(0xe0, 0xaf, 0x68),
                    error: Colour::Rgb(0xf7, 0x76, 0x8e),
                    background: Colour::Rgb(0x1a, 0x1b, 0x26),
                    surface: Colour::Rgb(0x29, 0x2e, 0x42),
                },
            },
        light: Some(
            // Day, mapped as Night is; `error` is red1, the darker red.
            Bundled {
                id: "tokyo-night-day",
                label: "Tokyo Night Day",
                base: Base {
                    text: Colour::Rgb(0x37, 0x60, 0xbf),
                    accent: Colour::Rgb(0x2e, 0x7d, 0xe9),
                    muted: Colour::Rgb(0x61, 0x72, 0xb0),
                    dim: Colour::Rgb(0x68, 0x70, 0x9a),
                    success: Colour::Rgb(0x58, 0x75, 0x39),
                    warning: Colour::Rgb(0x8c, 0x6c, 0x3e),
                    error: Colour::Rgb(0xc6, 0x43, 0x43),
                    background: Colour::Rgb(0xe1, 0xe2, 0xe7),
                    surface: Colour::Rgb(0xc4, 0xc8, 0xda),
                },
            },
        ),
    },
    // Gruvbox palette (MIT licence, © Pavel Pertsev): <https://github.com/morhetz/gruvbox>.
    Family {
        name: "gruvbox",
        dark:
            // Dark, medium contrast: the bright colours on bg0, with `accent` orange, `muted` fg4,
            // `dim` gray and `surface` bg1.
            Bundled {
                id: "gruvbox-dark",
                label: "Gruvbox Dark",
                base: Base {
                    text: Colour::Rgb(0xeb, 0xdb, 0xb2),
                    accent: Colour::Rgb(0xfe, 0x80, 0x19),
                    muted: Colour::Rgb(0xa8, 0x99, 0x84),
                    dim: Colour::Rgb(0x92, 0x83, 0x74),
                    success: Colour::Rgb(0xb8, 0xbb, 0x26),
                    warning: Colour::Rgb(0xfa, 0xbd, 0x2f),
                    error: Colour::Rgb(0xfb, 0x49, 0x34),
                    background: Colour::Rgb(0x28, 0x28, 0x28),
                    surface: Colour::Rgb(0x3c, 0x38, 0x36),
                },
            },
        light: Some(
            // Light, medium contrast: the faded colours on bg0, with `accent` orange, `muted` fg4,
            // `dim` gray and `surface` bg1.
            Bundled {
                id: "gruvbox-light",
                label: "Gruvbox Light",
                base: Base {
                    text: Colour::Rgb(0x3c, 0x38, 0x36),
                    accent: Colour::Rgb(0xaf, 0x3a, 0x03),
                    muted: Colour::Rgb(0x7c, 0x6f, 0x64),
                    dim: Colour::Rgb(0x92, 0x83, 0x74),
                    success: Colour::Rgb(0x79, 0x74, 0x0e),
                    warning: Colour::Rgb(0xb5, 0x76, 0x14),
                    error: Colour::Rgb(0x9d, 0x00, 0x06),
                    background: Colour::Rgb(0xfb, 0xf1, 0xc7),
                    surface: Colour::Rgb(0xeb, 0xdb, 0xb2),
                },
            },
        ),
    },
    // Dracula palette (MIT licence, © Dracula Theme): <https://github.com/dracula/dracula-theme>.
    Family {
        name: "dracula",
        dark:
            // Dracula: `accent` is Purple, `dim` Comment and `surface` Current Line. The palette
            // has no tone between the foreground and Comment, so `muted` is their midpoint.
            Bundled {
                id: "dracula-dark",
                label: "Dracula",
                base: Base {
                    text: Colour::Rgb(0xf8, 0xf8, 0xf2),
                    accent: Colour::Rgb(0xbd, 0x93, 0xf9),
                    muted: Colour::Rgb(0xad, 0xb5, 0xcb),
                    dim: Colour::Rgb(0x62, 0x72, 0xa4),
                    success: Colour::Rgb(0x50, 0xfa, 0x7b),
                    warning: Colour::Rgb(0xff, 0xb8, 0x6c),
                    error: Colour::Rgb(0xff, 0x55, 0x55),
                    background: Colour::Rgb(0x28, 0x2a, 0x36),
                    surface: Colour::Rgb(0x44, 0x47, 0x5a),
                },
            },
        light: Some(
            // Alucard, Dracula's light palette: `accent` is Purple, `muted` Comment and `surface`
            // Selection. The palette has no tone between Comment and the background, so `dim` is
            // their midpoint.
            Bundled {
                id: "dracula-light",
                label: "Dracula Alucard",
                base: Base {
                    text: Colour::Rgb(0x1f, 0x1f, 0x1f),
                    accent: Colour::Rgb(0x64, 0x4a, 0xc9),
                    muted: Colour::Rgb(0x6c, 0x66, 0x4b),
                    dim: Colour::Rgb(0xb6, 0xb0, 0x9b),
                    success: Colour::Rgb(0x14, 0x71, 0x0a),
                    warning: Colour::Rgb(0xa3, 0x4d, 0x14),
                    error: Colour::Rgb(0xcb, 0x3a, 0x2a),
                    background: Colour::Rgb(0xff, 0xfb, 0xeb),
                    surface: Colour::Rgb(0xcf, 0xcf, 0xde),
                },
            },
        ),
    },
    // Nord palette (MIT licence, © Sven Greb): <https://github.com/nordtheme/nord>.
    Family {
        name: "nord",
        dark:
            // `text` is nord4, `accent` nord8, `dim` nord3 as nord-vim brightens it for comments,
            // `background` nord0 and `surface` nord1. `muted` is the midpoint of nord4 and that
            // `dim`. Nord has no light palette.
            Bundled {
                id: "nord",
                label: "Nord",
                base: Base {
                    text: Colour::Rgb(0xd8, 0xde, 0xe9),
                    accent: Colour::Rgb(0x88, 0xc0, 0xd0),
                    muted: Colour::Rgb(0x9c, 0xa6, 0xb8),
                    dim: Colour::Rgb(0x61, 0x6e, 0x88),
                    success: Colour::Rgb(0xa3, 0xbe, 0x8c),
                    warning: Colour::Rgb(0xeb, 0xcb, 0x8b),
                    error: Colour::Rgb(0xbf, 0x61, 0x6a),
                    background: Colour::Rgb(0x2e, 0x34, 0x40),
                    surface: Colour::Rgb(0x3b, 0x42, 0x52),
                },
            },
        light: None,
    },
    // Rosé Pine palette (MIT licence, © Rosé Pine): <https://github.com/rose-pine/neovim>.
    Family {
        name: "rose-pine",
        dark:
            // Main: `accent` is iris, `muted` subtle, `dim` muted, `success` foam (the palette has
            // no green), `warning` gold, `error` love, `background` base and `surface` overlay.
            Bundled {
                id: "rose-pine-main",
                label: "Rose Pine",
                base: Base {
                    text: Colour::Rgb(0xe0, 0xde, 0xf4),
                    accent: Colour::Rgb(0xc4, 0xa7, 0xe7),
                    muted: Colour::Rgb(0x90, 0x8c, 0xaa),
                    dim: Colour::Rgb(0x6e, 0x6a, 0x86),
                    success: Colour::Rgb(0x9c, 0xcf, 0xd8),
                    warning: Colour::Rgb(0xf6, 0xc1, 0x77),
                    error: Colour::Rgb(0xeb, 0x6f, 0x92),
                    background: Colour::Rgb(0x19, 0x17, 0x24),
                    surface: Colour::Rgb(0x26, 0x23, 0x3a),
                },
            },
        light: Some(
            // Dawn, mapped as Main is.
            Bundled {
                id: "rose-pine-dawn",
                label: "Rose Pine Dawn",
                base: Base {
                    text: Colour::Rgb(0x46, 0x42, 0x61),
                    accent: Colour::Rgb(0x90, 0x7a, 0xa9),
                    muted: Colour::Rgb(0x79, 0x75, 0x93),
                    dim: Colour::Rgb(0x98, 0x93, 0xa5),
                    success: Colour::Rgb(0x56, 0x94, 0x9f),
                    warning: Colour::Rgb(0xea, 0x9d, 0x34),
                    error: Colour::Rgb(0xb4, 0x63, 0x7a),
                    background: Colour::Rgb(0xfa, 0xf4, 0xed),
                    surface: Colour::Rgb(0xf2, 0xe9, 0xe1),
                },
            },
        ),
    },
    // Atom's One syntax palettes (MIT licence, © GitHub): <https://github.com/atom/one-dark-
    // syntax> and <https://github.com/atom/one-light-syntax>, with the hex values the Atom ports
    // share.
    Family {
        name: "one",
        dark:
            // One Dark: `accent` is blue, `muted` and `dim` the second and third monochrome tones
            // and `surface` the visual selection grey of onedark.vim.
            Bundled {
                id: "one-dark",
                label: "One Dark",
                base: Base {
                    text: Colour::Rgb(0xab, 0xb2, 0xbf),
                    accent: Colour::Rgb(0x61, 0xaf, 0xef),
                    muted: Colour::Rgb(0x82, 0x89, 0x97),
                    dim: Colour::Rgb(0x5c, 0x63, 0x70),
                    success: Colour::Rgb(0x98, 0xc3, 0x79),
                    warning: Colour::Rgb(0xe5, 0xc0, 0x7b),
                    error: Colour::Rgb(0xe0, 0x6c, 0x75),
                    background: Colour::Rgb(0x28, 0x2c, 0x34),
                    surface: Colour::Rgb(0x3e, 0x44, 0x52),
                },
            },
        light: Some(
            // One Light, mapped as One Dark is, with a `surface` of the light selection grey.
            Bundled {
                id: "one-light",
                label: "One Light",
                base: Base {
                    text: Colour::Rgb(0x38, 0x3a, 0x42),
                    accent: Colour::Rgb(0x40, 0x78, 0xf2),
                    muted: Colour::Rgb(0x69, 0x6c, 0x77),
                    dim: Colour::Rgb(0xa0, 0xa1, 0xa7),
                    success: Colour::Rgb(0x50, 0xa1, 0x4f),
                    warning: Colour::Rgb(0xc1, 0x84, 0x01),
                    error: Colour::Rgb(0xe4, 0x56, 0x49),
                    background: Colour::Rgb(0xfa, 0xfa, 0xfa),
                    surface: Colour::Rgb(0xe5, 0xe5, 0xe6),
                },
            },
        ),
    },
    // kanagawa.nvim palette (MIT licence, © rebelot): <https://github.com/rebelot/kanagawa.nvim>.
    Family {
        name: "kanagawa",
        dark:
            // Wave: `text` is fujiWhite, `accent` crystalBlue, `muted` oldWhite, `dim` fujiGray,
            // `background` sumiInk3 and `surface` sumiInk4.
            Bundled {
                id: "kanagawa-wave",
                label: "Kanagawa Wave",
                base: Base {
                    text: Colour::Rgb(0xdc, 0xd7, 0xba),
                    accent: Colour::Rgb(0x7e, 0x9c, 0xd8),
                    muted: Colour::Rgb(0xc8, 0xc0, 0x93),
                    dim: Colour::Rgb(0x72, 0x71, 0x69),
                    success: Colour::Rgb(0x98, 0xbb, 0x6c),
                    warning: Colour::Rgb(0xe6, 0xc3, 0x84),
                    error: Colour::Rgb(0xe4, 0x68, 0x76),
                    background: Colour::Rgb(0x1f, 0x1f, 0x28),
                    surface: Colour::Rgb(0x2a, 0x2a, 0x37),
                },
            },
        light: Some(
            // Lotus: `text` is lotusInk1, `accent` lotusBlue4, `muted` lotusGray2, `dim`
            // lotusGray3, `warning` lotusOrange, `background` lotusWhite3 and `surface`
            // lotusWhite2.
            Bundled {
                id: "kanagawa-lotus",
                label: "Kanagawa Lotus",
                base: Base {
                    text: Colour::Rgb(0x54, 0x54, 0x64),
                    accent: Colour::Rgb(0x4d, 0x69, 0x9b),
                    muted: Colour::Rgb(0x71, 0x6e, 0x61),
                    dim: Colour::Rgb(0x8a, 0x89, 0x80),
                    success: Colour::Rgb(0x6f, 0x89, 0x4e),
                    warning: Colour::Rgb(0xcc, 0x6d, 0x00),
                    error: Colour::Rgb(0xc8, 0x40, 0x53),
                    background: Colour::Rgb(0xf2, 0xec, 0xbc),
                    surface: Colour::Rgb(0xe5, 0xdd, 0xb0),
                },
            },
        ),
    },
    // Everforest palette, medium contrast (MIT licence, © sainnhe):
    // <https://github.com/sainnhe/everforest>.
    Family {
        name: "everforest",
        dark:
            // Dark: `accent` is blue, `muted` grey2, `dim` grey1, `background` bg0 and `surface`
            // bg2.
            Bundled {
                id: "everforest-dark",
                label: "Everforest Dark",
                base: Base {
                    text: Colour::Rgb(0xd3, 0xc6, 0xaa),
                    accent: Colour::Rgb(0x7f, 0xbb, 0xb3),
                    muted: Colour::Rgb(0x9d, 0xa9, 0xa0),
                    dim: Colour::Rgb(0x85, 0x92, 0x89),
                    success: Colour::Rgb(0xa7, 0xc0, 0x80),
                    warning: Colour::Rgb(0xdb, 0xbc, 0x7f),
                    error: Colour::Rgb(0xe6, 0x7e, 0x80),
                    background: Colour::Rgb(0x2d, 0x35, 0x3b),
                    surface: Colour::Rgb(0x3d, 0x48, 0x4d),
                },
            },
        light: Some(
            // Light, mapped as Dark is, with `surface` bg3.
            Bundled {
                id: "everforest-light",
                label: "Everforest Light",
                base: Base {
                    text: Colour::Rgb(0x5c, 0x6a, 0x72),
                    accent: Colour::Rgb(0x3a, 0x94, 0xc5),
                    muted: Colour::Rgb(0x82, 0x91, 0x81),
                    dim: Colour::Rgb(0x93, 0x9f, 0x91),
                    success: Colour::Rgb(0x8d, 0xa1, 0x01),
                    warning: Colour::Rgb(0xdf, 0xa0, 0x00),
                    error: Colour::Rgb(0xf8, 0x55, 0x52),
                    background: Colour::Rgb(0xfd, 0xf6, 0xe3),
                    surface: Colour::Rgb(0xe6, 0xe2, 0xcc),
                },
            },
        ),
    },
    // Solarized palette (MIT licence, © Ethan Schoonover):
    // <https://github.com/altercation/solarized>.
    Family {
        name: "solarized",
        dark:
            // Dark: `text` is base1, `muted` base0, `dim` base01, `accent` blue, `background`
            // base03 and `surface` base02.
            Bundled {
                id: "solarized-dark",
                label: "Solarized Dark",
                base: Base {
                    text: Colour::Rgb(0x93, 0xa1, 0xa1),
                    accent: Colour::Rgb(0x26, 0x8b, 0xd2),
                    muted: Colour::Rgb(0x83, 0x94, 0x96),
                    dim: Colour::Rgb(0x58, 0x6e, 0x75),
                    success: Colour::Rgb(0x85, 0x99, 0x00),
                    warning: Colour::Rgb(0xb5, 0x89, 0x00),
                    error: Colour::Rgb(0xdc, 0x32, 0x2f),
                    background: Colour::Rgb(0x00, 0x2b, 0x36),
                    surface: Colour::Rgb(0x07, 0x36, 0x42),
                },
            },
        light: Some(
            // Light: `text` is base01, `muted` base00, `dim` base1, `accent` blue, `background`
            // base3 and `surface` base2.
            Bundled {
                id: "solarized-light",
                label: "Solarized Light",
                base: Base {
                    text: Colour::Rgb(0x58, 0x6e, 0x75),
                    accent: Colour::Rgb(0x26, 0x8b, 0xd2),
                    muted: Colour::Rgb(0x65, 0x7b, 0x83),
                    dim: Colour::Rgb(0x93, 0xa1, 0xa1),
                    success: Colour::Rgb(0x85, 0x99, 0x00),
                    warning: Colour::Rgb(0xb5, 0x89, 0x00),
                    error: Colour::Rgb(0xdc, 0x32, 0x2f),
                    background: Colour::Rgb(0xfd, 0xf6, 0xe3),
                    surface: Colour::Rgb(0xee, 0xe8, 0xd5),
                },
            },
        ),
    },
];

/// What the user gets when `extends` names nothing: the Catppuccin family.
pub(super) const DEFAULT: Extends = Extends::Family(&FAMILIES[0]);

/// Every bundled theme in the order a picker lists them: by family name, and within a family the
/// dark variant before the light one.
pub(super) fn all() -> Vec<&'static Bundled> {
    let mut families: Vec<&Family> = FAMILIES.iter().collect();
    families.sort_by_key(|family| family.name);
    families.into_iter().flat_map(Family::variants).collect()
}

/// The bundled theme whose id is `id`.
pub(super) fn variant(id: &str) -> Option<&'static Bundled> {
    FAMILIES
        .iter()
        .flat_map(Family::variants)
        .find(|variant| variant.id == id)
}

/// What `name` stands for: a family, or the id of one of its variants.
pub(super) fn find(name: &str) -> Option<Extends> {
    FAMILIES
        .iter()
        .find(|family| family.name == name)
        .map(Extends::Family)
        .or_else(|| variant(name).map(Extends::Variant))
}

/// What `extends` may name: each family, followed by its variants.
pub(super) fn names() -> Vec<&'static str> {
    let mut names = Vec::new();
    for family in &FAMILIES {
        names.push(family.name);
        names.extend(family.variants().map(|variant| variant.id));
    }
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant_ids(extends: Extends, tone: Tone) -> &'static str {
        extends.resolve(tone).id
    }

    #[test]
    fn a_name_is_a_family_or_the_id_of_one_variant() {
        let family = find("catppuccin").unwrap();
        let latte = find("catppuccin-latte").unwrap();

        assert!(matches!(family, Extends::Family(_)));
        assert!(matches!(latte, Extends::Variant(_)));
        assert_eq!(variant_ids(latte, Tone::Dark), "catppuccin-latte");
        assert!(find("nord-light").is_none());
    }

    #[test]
    fn a_family_gives_the_variant_that_suits_the_terminal() {
        let family = find("gruvbox").unwrap();

        assert_eq!(variant_ids(family, Tone::Dark), "gruvbox-dark");
        assert_eq!(variant_ids(family, Tone::Light), "gruvbox-light");
    }

    #[test]
    fn a_pinned_variant_ignores_the_terminal() {
        let pinned = find("solarized-dark").unwrap();

        assert_eq!(variant_ids(pinned, Tone::Light), "solarized-dark");
    }

    #[test]
    fn a_family_with_only_a_dark_variant_gives_it_to_every_terminal() {
        let nord = find("nord").unwrap();

        assert_eq!(variant_ids(nord, Tone::Dark), "nord");
        assert_eq!(variant_ids(nord, Tone::Light), "nord");
    }

    #[test]
    fn the_names_extends_may_use_are_each_family_followed_by_its_variants() {
        let names = names();

        assert_eq!(
            names[..3],
            ["catppuccin", "catppuccin-mocha", "catppuccin-latte"]
        );
        assert_eq!(names.iter().filter(|name| **name == "nord").count(), 1);
        assert_eq!(
            FAMILIES.len(),
            10,
            "the agreed shortlist of families is bundled"
        );
    }

    #[test]
    fn the_catalogue_is_ordered_by_family_with_dark_before_light() {
        let ids: Vec<&str> = all().into_iter().map(Bundled::id).collect();

        assert_eq!(ids.len(), 19);
        assert_eq!(
            ids[..5],
            [
                "catppuccin-mocha",
                "catppuccin-latte",
                "dracula-dark",
                "dracula-light",
                "everforest-dark"
            ]
        );
        assert_eq!(ids.last(), Some(&"tokyo-night-day"));
        let nord = ids.iter().position(|id| *id == "nord").unwrap();
        assert_eq!(
            ids.get(nord + 1),
            Some(&"one-dark"),
            "nord has no light variant"
        );
    }

    #[test]
    fn every_variant_has_a_label_of_its_own_and_is_found_by_its_id() {
        let mut labels: Vec<&str> = all().into_iter().map(Bundled::label).collect();
        labels.sort_unstable();
        labels.dedup();

        assert_eq!(labels.len(), 19);
        for theme in all() {
            assert_eq!(variant(theme.id()), Some(theme));
        }
        assert_eq!(variant("catppuccin"), None, "a family is not a variant");
    }

    #[test]
    fn no_name_means_two_things() {
        let mut variants: Vec<&str> = FAMILIES
            .iter()
            .flat_map(Family::variants)
            .map(|variant| variant.id)
            .collect();
        variants.sort_unstable();
        variants.dedup();
        let count = FAMILIES.iter().flat_map(Family::variants).count();
        assert_eq!(variants.len(), count, "variant ids are unique");

        for family in &FAMILIES {
            let clash = family
                .variants()
                .any(|variant| variant.id == family.name && family.light.is_some());
            assert!(
                !clash,
                "`{}` names the family and pins its dark variant",
                family.name
            );
        }
    }

    #[test]
    fn every_bundled_theme_colours_every_required_key() {
        for variant in FAMILIES.iter().flat_map(Family::variants) {
            let keys: Vec<Key> = variant.base.colours().map(|(key, _)| key).to_vec();

            assert_eq!(keys, Key::REQUIRED, "{}", variant.id);
        }
    }

    #[test]
    fn a_light_variant_has_a_light_background_and_a_dark_variant_a_dark_one() {
        let lightness = |colour: Colour| {
            let Colour::Rgb(red, green, blue) = colour else {
                panic!("a bundled background is RGB, not {colour:?}");
            };
            (u32::from(red) + u32::from(green) + u32::from(blue)) / 3
        };
        for family in &FAMILIES {
            assert!(
                lightness(family.dark.base.background) < 128,
                "{}",
                family.name
            );
            if let Some(light) = &family.light {
                assert!(lightness(light.base.background) > 128, "{}", light.id);
            }
        }
    }
}
