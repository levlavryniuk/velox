//! The bundled themes as a list to choose from: a row for each with swatches of its colours, and
//! under the list a sample of the selected one.
//!
//! Both are drawn from the theme the user would get by choosing it, overrides from `theme.toml`
//! included, not from the bundled colours alone.

use velox_protocol::Role;

use crate::picker::{Entry, Picker};
use crate::style::{Line, Span, Style};
use crate::theme::{BundledTheme, Colour, Key, Theme};

/// What a swatch is made of: two cells in the colour it shows.
const SWATCH: &str = "██";
/// What stands in for a swatch of the terminal's own colour, which is not one to draw.
const OWN_COLOUR: &str = "··";
/// How wide each word of the sample is, so that its lines are as wide as one another.
const SAMPLE_WORD: usize = 9;

/// What a row shows a swatch of, in order.
const SWATCHED: [Key; 7] = [
    Key::Background,
    Key::Surface,
    Key::Role(Role::Text),
    Key::Role(Role::Accent),
    Key::Role(Role::Success),
    Key::Role(Role::Warning),
    Key::Role(Role::Error),
];

/// The bundled themes to choose from, with the one `current` is built on under the cursor.
pub(crate) fn picker(current: &Theme) -> Picker<&'static BundledTheme> {
    let previews = current.previews();
    let selected = previews
        .iter()
        .position(|preview| preview.bundled().id() == current.bundled().id())
        .unwrap_or_default();
    let entries = previews.iter().map(entry).collect();
    Picker::new("Theme", entries, selected)
}

/// The entry of the theme that `preview` is: how the user's overrides make it look.
fn entry(preview: &Theme) -> Entry<&'static BundledTheme> {
    let bundled = preview.bundled();
    Entry {
        label: bundled.label().to_owned(),
        note: String::new(),
        detail: detail(preview),
        trail: SWATCHED
            .iter()
            .map(|key| swatch(preview.colour(*key)))
            .collect(),
        value: bundled,
    }
}

fn swatch(colour: Colour) -> Span {
    if colour == Colour::Default {
        Span::new(OWN_COLOUR, Style::of(Role::Dim))
    } else {
        Span::new(SWATCH, Style::fixed(colour))
    }
}

/// What the detail pane says of `preview`: what choosing it saves, how its roles look on its
/// surface, and what it does with the terminal's background and the surface.
fn detail(preview: &Theme) -> Vec<Line> {
    let bundled = preview.bundled();
    let title = Line::new(vec![
        Span::new(bundled.label(), Style::PLAIN.bold()),
        Span::new(
            &format!("  extends = \"{}\"", bundled.id()),
            Style::of(Role::Muted),
        ),
    ]);
    vec![
        title,
        sample(
            preview,
            [
                ("Text", Role::Text),
                ("Accent", Role::Accent),
                ("Muted", Role::Muted),
            ],
        ),
        sample(
            preview,
            [
                ("Success", Role::Success),
                ("Warning", Role::Warning),
                ("Error", Role::Error),
            ],
        ),
        grounds(preview),
    ]
}

/// `words`, each in the colour `preview` gives its role, on the surface of `preview`, which is
/// as wide for every line of the sample.
fn sample(preview: &Theme, words: [(&str, Role); 3]) -> Line {
    let surface = preview.colour(Key::Surface);
    let on_surface = |style: Style| {
        if surface == Colour::Default {
            style
        } else {
            style.on(surface)
        }
    };
    let mut spans = vec![Span::new(" ", on_surface(Style::fixed(Colour::Default)))];
    spans.extend(words.map(|(word, role)| {
        let colour = preview.colour(Key::Role(role));
        Span::new(
            &format!("{word:<SAMPLE_WORD$}"),
            on_surface(Style::fixed(colour)),
        )
    }));
    Line::new(spans)
}

/// What `preview` does with the terminal's background and with the card surface: a swatch of the
/// colour it sets, or that it leaves them to the terminal.
fn grounds(preview: &Theme) -> Line {
    let separator = Span::new(" · ", Style::of(Role::Muted));
    let mut spans = ground(preview, Key::Background, "background", "terminal default");
    spans.push(separator);
    spans.extend(ground(preview, Key::Surface, "surface", "no fill"));
    Line::new(spans)
}

fn ground(preview: &Theme, key: Key, name: &str, own: &str) -> Vec<Span> {
    let colour = preview.colour(key);
    if colour == Colour::Default {
        vec![Span::new(&format!("{name}: {own}"), Style::of(Role::Muted))]
    } else {
        vec![
            swatch(colour),
            Span::new(&format!(" {name}"), Style::of(Role::Muted)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;
    use crate::keymap::Keymap;
    use crate::picker::Pick;

    /// The theme `source` is, the text of a theme file, on a terminal that declares true colour.
    fn theme(source: &str) -> Theme {
        Theme::parse(source, Path::new("theme.toml"), Some("truecolor")).unwrap()
    }

    fn rows(picker: &Picker<&'static BundledTheme>, width: usize) -> Vec<Line> {
        picker.view(width, 30, &Keymap::default()).rows
    }

    fn texts(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::text).collect()
    }

    fn press(
        picker: &mut Picker<&'static BundledTheme>,
        code: KeyCode,
    ) -> Pick<&'static BundledTheme> {
        picker.handle(KeyEvent::new(code, KeyModifiers::NONE), &Keymap::default())
    }

    #[test]
    fn the_theme_in_use_is_under_the_cursor() {
        let latte = theme("extends = \"catppuccin-latte\"");

        let shown = texts(&rows(&picker(&latte), 60));

        assert!(
            shown.iter().any(|row| row.contains("▸ Catppuccin Latte")),
            "{shown:#?}"
        );
    }

    #[test]
    fn a_family_is_under_the_cursor_as_the_variant_it_resolved_to() {
        let light = theme("extends = \"gruvbox\"").for_tone(crate::theme::Tone::Light);

        let shown = texts(&rows(&picker(&light), 60));

        assert!(
            shown.iter().any(|row| row.contains("▸ Gruvbox Light")),
            "{shown:#?}"
        );
    }

    #[test]
    fn the_list_is_by_family_with_dark_before_light() {
        let mut picker = picker(&Theme::truecolour(""));
        let mut ids = Vec::new();
        while let Some(bundled) = picker.under_cursor().copied() {
            if ids.last() == Some(&bundled.id()) {
                break;
            }
            ids.push(bundled.id());
            press(&mut picker, KeyCode::Down);
        }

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
    }

    #[test]
    fn typing_searches_the_family_and_the_variant() {
        let mut picker = picker(&Theme::truecolour(""));
        for typed in "latte".chars() {
            press(&mut picker, KeyCode::Char(typed));
        }

        assert!(
            matches!(press(&mut picker, KeyCode::Enter), Pick::Chosen(b) if b.id() == "catppuccin-latte")
        );
    }

    #[test]
    fn a_row_has_swatches_of_what_the_user_would_get_overrides_included() {
        let theme = Theme::truecolour("accent = \"#ff0000\"");

        let row = rows(&picker(&theme), 60)
            .into_iter()
            .find(|row| row.text().contains("Catppuccin Latte"))
            .unwrap();

        let annotated = row.annotated();
        assert!(
            annotated.contains("‹Rgb(239, 241, 245): ██›"),
            "Latte's own background: {annotated}"
        );
        assert!(
            annotated.contains("‹Rgb(255, 0, 0): ██›"),
            "the user's accent: {annotated}"
        );
    }

    #[test]
    fn a_colour_the_terminal_owns_is_labelled_not_drawn() {
        let theme = Theme::truecolour("background = \"default\"\nsurface = \"default\"");

        let shown = rows(&picker(&theme), 60);

        let row = shown.iter().find(|row| row.text().contains("▸")).unwrap();
        assert!(row.text().contains("····██"), "{}", row.text());
        let detail = texts(&shown).join("\n");
        assert!(
            detail.contains("background: terminal default · surface: no fill"),
            "{detail}"
        );
    }

    #[test]
    fn the_sample_shows_the_roles_on_the_surface_of_the_theme_being_looked_at() {
        let sample = rows(&picker(&Theme::truecolour("")), 60)
            .into_iter()
            .find(|row| row.text().contains("Text"))
            .unwrap();

        let annotated = sample.annotated();
        assert!(
            annotated.contains("‹Rgb(205, 214, 244)+on Rgb(49, 50, 68): Text     ›"),
            "{annotated}"
        );
    }

    /// The swatches the row of `label` shows when the terminal is `width` columns wide.
    fn swatches_at(width: usize, label: &str) -> usize {
        let shown = rows(&picker(&Theme::truecolour("")), width);
        let row = shown.iter().find(|row| row.text().contains(label)).unwrap();
        assert!(
            row.text().contains(label),
            "the label is whole: {}",
            row.text()
        );
        assert!(row.width() <= width, "{width}: {}", row.text());
        row.text().matches('█').count() / 2
    }

    #[test]
    fn a_narrow_terminal_keeps_every_label_whole_and_gives_up_swatches_from_the_right() {
        // The widest label takes 16 of the columns, the marker 3 and the gap before the swatches 2.
        assert_eq!(swatches_at(60, "Catppuccin Mocha"), 7);
        assert_eq!(swatches_at(35, "Catppuccin Mocha"), 7);
        assert_eq!(swatches_at(30, "Catppuccin Mocha"), 4);
        assert_eq!(swatches_at(24, "Catppuccin Mocha"), 1);
        assert_eq!(swatches_at(21, "Catppuccin Mocha"), 0);
    }

    #[test]
    fn every_row_gives_up_the_same_swatches_whatever_its_label() {
        assert_eq!(swatches_at(30, "Catppuccin Latte"), 4);
    }
}
