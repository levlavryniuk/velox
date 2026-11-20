//! The colours the TUI draws in.
//!
//! A [`Theme`] is a bundled theme with the user's overrides from `theme.toml` on top. Nothing
//! else in the TUI knows a colour: text says what it *means* with a role or a named part, and the
//! theme says how that looks.

mod bundled;
mod colour;
mod file;
mod key;

use std::io;
use std::path::Path;

use colour::{Colour, Depth, Ground};
use file::Choice;
use key::Key;

pub use bundled::Tone;
pub use file::ThemeError;
pub(crate) use key::Part;

use crate::style::Ink;
use crate::terminal_background::Rgb;

/// The colours of the TUI: one for each role, for the terminal's background and the card
/// surface, and for each named part of the TUI.
#[derive(Debug, Clone)]
pub struct Theme {
    depth: Depth,
    /// The terminal this theme was resolved for.
    tone: Tone,
    /// What the file asked for, which the theme can be resolved from again for another [`Tone`].
    choice: Choice,
    /// A colour for every [`Key`].
    colours: Vec<(Key, Colour)>,
}

/// Two themes are equal when they draw the same, however each was written.
impl PartialEq for Theme {
    fn eq(&self, other: &Self) -> bool {
        self.depth == other.depth && self.colours == other.colours
    }
}

impl Eq for Theme {}

impl Default for Theme {
    /// Catppuccin Mocha, with the colour depth the terminal declares.
    fn default() -> Self {
        Self::resolve(Choice::default(), Depth::detect(), Tone::Dark)
    }
}

impl Theme {
    /// Reads the theme file at `path`. A file that is not there is the default theme; one that
    /// is invalid is an error, with its place.
    ///
    /// # Errors
    ///
    /// Returns [`ThemeError`] when the file cannot be read, is malformed, or names a key, a
    /// bundled theme or a colour that does not exist; the message carries the file, line and
    /// column of every problem.
    pub fn load(path: &Path) -> Result<Self, ThemeError> {
        match std::fs::read_to_string(path) {
            Ok(source) => Self::parse_at(&source, path, Depth::detect()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ThemeError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// The theme that `source`, the text of a theme file at `path`, describes, for a dark
    /// terminal until [`Theme::for_tone`] says otherwise. `colorterm` is what the terminal's
    /// `COLORTERM` says: RGB colours are approximated with the 256-colour palette unless it is
    /// `truecolor` or `24bit`.
    ///
    /// # Errors
    ///
    /// Returns [`ThemeError`] as [`Theme::load`] does, for everything but reading.
    pub fn parse(source: &str, path: &Path, colorterm: Option<&str>) -> Result<Self, ThemeError> {
        Self::parse_at(source, path, Depth::of(colorterm))
    }

    fn parse_at(source: &str, path: &Path, depth: Depth) -> Result<Self, ThemeError> {
        let choice = file::read(source, path)?;
        Ok(Self::resolve(choice, depth, Tone::Dark))
    }

    /// This theme for a terminal of `tone`: a family the file extends gives the variant that
    /// suits it, and a pinned variant stays as it is. The file's overrides apply either way.
    #[must_use]
    pub fn for_tone(&self, tone: Tone) -> Self {
        Self::resolve(self.choice.clone(), self.depth, tone)
    }

    /// The tone of the terminal this theme was resolved for.
    pub(crate) fn tone(&self) -> Tone {
        self.tone
    }

    /// The bundled theme `choice` extends, as it is for a terminal of `tone`, with its overrides
    /// on top. A part nobody set takes the colour its role ended up with, overrides included.
    fn resolve(choice: Choice, depth: Depth, tone: Tone) -> Self {
        let base = choice.extends.unwrap_or(bundled::DEFAULT).resolve(tone);
        let overridden = |key: Key| {
            choice
                .overrides
                .iter()
                .rev()
                .find(|(set, _)| *set == key)
                .map(|(_, colour)| *colour)
        };
        let mut colours: Vec<(Key, Colour)> = base
            .base
            .colours()
            .map(|(key, colour)| (key, overridden(key).unwrap_or(colour)))
            .to_vec();
        for part in Part::ALL {
            let key = Key::Part(part);
            let colour =
                overridden(key).unwrap_or_else(|| colour_in(&colours, Key::Role(part.fallback())));
            colours.push((key, colour));
        }
        Self {
            depth,
            tone,
            choice,
            colours,
        }
    }

    /// Catppuccin Mocha in true colour, with `colors`, the body of a `[colors]` table, on top.
    #[cfg(test)]
    pub(crate) fn truecolour(colors: &str) -> Self {
        let source = format!("[colors]\n{colors}");
        Self::parse(&source, Path::new("theme.toml"), Some("truecolor")).unwrap()
    }

    /// The SGR parameters that colour the text of `ink`, or `None` when it is the terminal's own.
    pub(crate) fn foreground(&self, ink: Ink) -> Option<String> {
        let key = match ink {
            Ink::Role(role) => Key::Role(role),
            Ink::Part(part) => Key::Part(part),
        };
        colour_in(&self.colours, key).sgr(Ground::Foreground, self.depth)
    }

    /// The colour velox sets the terminal's background to, or `None` when the theme leaves it to
    /// the terminal. A terminal palette colour has no value that can be sent, so it leaves it
    /// to the terminal too.
    pub(crate) fn background(&self) -> Option<Rgb> {
        match colour_in(&self.colours, Key::Background) {
            Colour::Rgb(red, green, blue) => Some(Rgb::from_8bit(red, green, blue)),
            Colour::Default | Colour::Ansi(_) | Colour::Indexed(_) => None,
        }
    }

    /// The SGR parameters that fill a card, or `None` when cards are not filled.
    pub(crate) fn surface(&self) -> Option<String> {
        colour_in(&self.colours, Key::Surface).sgr(Ground::Background, self.depth)
    }
}

/// The colour `colours` gives `key`; they give one to every key.
fn colour_in(colours: &[(Key, Colour)], key: Key) -> Colour {
    colours
        .iter()
        .find(|(set, _)| *set == key)
        .map_or(Colour::Default, |(_, colour)| *colour)
}

#[cfg(test)]
mod tests {
    use velox_protocol::Role;

    use super::*;

    const PATH: &str = "/home/me/theme.toml";

    fn truecolour(source: &str) -> Theme {
        Theme::parse(source, Path::new(PATH), Some("truecolor")).unwrap()
    }

    fn problems(source: &str) -> Vec<String> {
        let error = Theme::parse(source, Path::new(PATH), Some("truecolor")).unwrap_err();
        error.to_string().lines().map(str::to_owned).collect()
    }

    fn role(theme: &Theme, role: Role) -> Option<String> {
        theme.foreground(Ink::Role(role))
    }

    fn part(theme: &Theme, part: Part) -> Option<String> {
        theme.foreground(Ink::Part(part))
    }

    #[test]
    fn an_empty_file_is_catppuccin_mocha() {
        let theme = truecolour("");

        assert_eq!(
            role(&theme, Role::Text).as_deref(),
            Some("38;2;205;214;244")
        );
        assert_eq!(
            role(&theme, Role::Error).as_deref(),
            Some("38;2;243;139;168")
        );
        assert_eq!(theme.surface().as_deref(), Some("48;2;49;50;68"));
    }

    #[test]
    fn extends_names_a_family_or_a_variant() {
        let plain = truecolour("");

        assert_eq!(truecolour("extends = \"catppuccin\""), plain);
        assert_eq!(truecolour("extends = \"catppuccin-mocha\""), plain);
    }

    const LATTE_TEXT: &str = "38;2;76;79;105";
    const MOCHA_TEXT: &str = "38;2;205;214;244";

    #[test]
    fn a_family_follows_the_terminals_tone() {
        let theme = truecolour("extends = \"catppuccin\"");

        assert_eq!(
            role(&theme.for_tone(Tone::Light), Role::Text).as_deref(),
            Some(LATTE_TEXT)
        );
        assert_eq!(
            role(&theme.for_tone(Tone::Dark), Role::Text).as_deref(),
            Some(MOCHA_TEXT)
        );
        assert_eq!(
            theme.for_tone(Tone::Light).for_tone(Tone::Dark),
            theme,
            "the choice is kept, so a theme can follow the terminal back"
        );
    }

    #[test]
    fn a_pinned_variant_stays_what_it_is_on_any_terminal() {
        let theme = truecolour("extends = \"catppuccin-mocha\"");

        assert_eq!(theme.for_tone(Tone::Light), theme);
    }

    #[test]
    fn overrides_apply_after_the_variant_is_resolved() {
        let theme = truecolour(
            "extends = \"catppuccin\"\n[colors]\naccent = \"#ff0000\"\nprompt = \"#00ff00\"",
        )
        .for_tone(Tone::Light);

        assert_eq!(role(&theme, Role::Text).as_deref(), Some(LATTE_TEXT));
        assert_eq!(role(&theme, Role::Accent).as_deref(), Some("38;2;255;0;0"));
        assert_eq!(part(&theme, Part::Prompt).as_deref(), Some("38;2;0;255;0"));
        assert_eq!(
            part(&theme, Part::Pointer).as_deref(),
            Some("38;2;255;0;0"),
            "a part nobody set follows the overridden role"
        );
    }

    #[test]
    fn a_family_without_a_light_variant_is_the_same_on_every_terminal() {
        let theme = truecolour("extends = \"nord\"");

        assert_eq!(theme.for_tone(Tone::Light), theme);
    }

    #[test]
    fn a_missing_file_is_the_default_theme() {
        let theme = Theme::load(Path::new("/no/such/dir/theme.toml")).unwrap();

        assert_eq!(theme, Theme::default());
    }

    #[test]
    fn an_override_replaces_a_role_and_leaves_the_others() {
        let theme =
            truecolour("[colors]\naccent = \"#ff0000\"\nwarning = 208\nerror = \"bright_red\"");

        assert_eq!(role(&theme, Role::Accent).as_deref(), Some("38;2;255;0;0"));
        assert_eq!(role(&theme, Role::Warning).as_deref(), Some("38;5;208"));
        assert_eq!(role(&theme, Role::Error).as_deref(), Some("91"));
        assert_eq!(role(&theme, Role::Text), role(&truecolour(""), Role::Text));
    }

    #[test]
    fn a_part_nobody_set_takes_the_colour_its_role_ended_up_with() {
        let theme =
            truecolour("[colors]\naccent = \"#ff0000\"\nmuted = \"#00ff00\"\ndim = \"#0000ff\"");

        assert_eq!(part(&theme, Part::Prompt), role(&theme, Role::Accent));
        assert_eq!(part(&theme, Part::Pointer), role(&theme, Role::Accent));
        assert_eq!(part(&theme, Part::CodeKeyword), role(&theme, Role::Accent));
        assert_eq!(part(&theme, Part::Border), role(&theme, Role::Muted));
        assert_eq!(part(&theme, Part::CodeComment), role(&theme, Role::Dim));
        assert_eq!(part(&theme, Part::CodeString), role(&theme, Role::Success));
        assert_eq!(
            part(&theme, Part::CodeConstant),
            role(&theme, Role::Warning)
        );
    }

    #[test]
    fn a_part_the_user_set_keeps_its_own_colour() {
        let theme =
            truecolour("[colors]\naccent = \"#ff0000\"\nborder = \"#123456\"\ncode_string = 2");

        assert_eq!(part(&theme, Part::Border).as_deref(), Some("38;2;18;52;86"));
        assert_eq!(part(&theme, Part::CodeString).as_deref(), Some("38;5;2"));
        assert_eq!(part(&theme, Part::Prompt), role(&theme, Role::Accent));
    }

    #[test]
    fn default_is_the_terminals_own_foreground_and_no_card_fill() {
        let theme = truecolour("[colors]\ntext = \"default\"\nsurface = \"default\"");

        assert_eq!(role(&theme, Role::Text), None);
        assert_eq!(theme.surface(), None);
    }

    #[test]
    fn without_truecolour_declared_rgb_is_approximated_by_the_palette() {
        let theme = Theme::parse("[colors]\ntext = \"#ff0000\"", Path::new(PATH), None).unwrap();

        assert_eq!(role(&theme, Role::Text).as_deref(), Some("38;5;196"));
        assert_eq!(theme.surface().as_deref(), Some("48;5;237"));
    }

    #[test]
    fn oklch_overrides_are_converted() {
        let theme = truecolour("[colors]\ntext = \"oklch(1 0 0)\"");

        assert_eq!(
            role(&theme, Role::Text).as_deref(),
            Some("38;2;255;255;255")
        );
    }

    #[test]
    fn every_problem_is_reported_with_its_file_line_and_column() {
        let found = problems(
            "extends = \"neon\"\n\
             [colors]\n\
             accent = \"#12\"\n\
             sparkle = \"red\"\n\
             text = 300\n\
             dim = true\n",
        );

        assert_eq!(found.len(), 5, "{found:#?}");
        assert!(
            found[0].starts_with(&format!("{PATH}:1:11: unknown theme `neon`: the bundled themes are catppuccin, catppuccin-mocha, catppuccin-latte, tokyo-night")),
            "{}", found[0]
        );
        assert!(
            found[1].starts_with(&format!("{PATH}:3:10: `accent`: `#12` is not a colour")),
            "{}",
            found[1]
        );
        assert!(
            found[2].starts_with(&format!(
                "{PATH}:4:1: unknown colour `sparkle`: the colours are text, accent"
            )),
            "{}",
            found[2]
        );
        assert!(
            found[3].starts_with(&format!(
                "{PATH}:5:8: `text`: palette index 300 is out of range"
            )),
            "{}",
            found[3]
        );
        assert!(
            found[4].starts_with(&format!(
                "{PATH}:6:7: `dim`: a colour is a string or an integer"
            )),
            "{}",
            found[4]
        );
    }

    #[test]
    fn an_unknown_top_level_key_and_misshapen_values_are_errors() {
        let found = problems("bogus = 1\nextends = 3\ncolors = \"x\"\n");

        assert_eq!(found.len(), 3, "{found:#?}");
        assert!(
            found[0].contains("1:1: unknown key `bogus`"),
            "{}",
            found[0]
        );
        assert!(
            found[1].contains("2:11: `extends` must be the name of a bundled theme"),
            "{}",
            found[1]
        );
        assert!(
            found[2].contains("3:10: `colors` must be a table"),
            "{}",
            found[2]
        );
    }

    #[test]
    fn toml_that_does_not_parse_is_an_error_with_its_place() {
        let found = problems("[colors\naccent = 1");

        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with(&format!("{PATH}:1:")), "{}", found[0]);
    }

    #[test]
    fn an_unreadable_file_is_an_error_that_names_it() {
        let dir = tempfile::tempdir().unwrap();

        let error = Theme::load(dir.path()).unwrap_err();

        assert!(matches!(error, ThemeError::Read { .. }), "{error}");
        assert!(
            error
                .to_string()
                .contains(&dir.path().display().to_string())
        );
    }
}
