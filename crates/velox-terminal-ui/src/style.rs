//! Styled text: spans with a semantic ink, lines made of spans, and their ANSI form.
//!
//! Nothing here knows a colour. A [`Role`], which plugins use too, or a named [`Part`] of the TUI
//! says what a span *means*; the [`Theme`] says how that looks when a line becomes
//! [ANSI](Line::to_ansi).

use unicode_width::UnicodeWidthStr;
pub(crate) use velox_protocol::Role;
use velox_protocol::{Image, StyledLine, StyledSpan};

use crate::table::Table;
use crate::theme::{Colour, Ground, Part, Theme};

/// What colours the text of a span: the role it plays, the named part of the TUI it is, or, for
/// showing what another theme looks like, a colour of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ink {
    Role(Role),
    Part(Part),
    /// A colour that is the same whichever theme is in effect.
    Fixed(Colour),
    /// Row `row` of the Thumbnail of the image the graphics module knows as `image`. Its cells
    /// become placeholders in the colour that names the image when they are drawn.
    Thumbnail {
        image: u64,
        row: usize,
    },
}

impl Default for Ink {
    fn default() -> Self {
        Self::Role(Role::Text)
    }
}

/// An ink plus the text modifiers, which are bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Style {
    pub(crate) ink: Ink,
    pub(crate) modifiers: u8,
    /// A colour of its own behind the text, the same whichever theme is in effect.
    pub(crate) behind: Option<Colour>,
}

impl Style {
    pub(crate) const PLAIN: Self = Self::of(Role::Text);

    const BOLD: u8 = 1;
    const ITALIC: u8 = 2;
    const UNDERLINE: u8 = 4;
    const STRIKETHROUGH: u8 = 8;
    const SURFACE: u8 = 16;
    const REVERSE: u8 = 32;

    pub(crate) const fn of(role: Role) -> Self {
        Self::with_ink(Ink::Role(role))
    }

    /// The style of a named part of the TUI.
    pub(crate) const fn part(part: Part) -> Self {
        Self::with_ink(Ink::Part(part))
    }

    /// Text in `colour`, whatever theme is in effect.
    pub(crate) const fn fixed(colour: Colour) -> Self {
        Self::with_ink(Ink::Fixed(colour))
    }

    /// Row `row` of the Thumbnail of `image`.
    pub(crate) const fn thumbnail(image: u64, row: usize) -> Self {
        Self::with_ink(Ink::Thumbnail { image, row })
    }

    const fn with_ink(ink: Ink) -> Self {
        Self {
            ink,
            modifiers: 0,
            behind: None,
        }
    }

    /// The style with `colour` behind the text, whatever theme is in effect.
    #[must_use]
    pub(crate) const fn on(self, colour: Colour) -> Self {
        Self {
            behind: Some(colour),
            ..self
        }
    }

    pub(crate) fn with_role(self, role: Role) -> Self {
        Self {
            ink: Ink::Role(role),
            ..self
        }
    }

    fn of_span(span: &StyledSpan) -> Self {
        [
            (span.bold, Self::BOLD),
            (span.italic, Self::ITALIC),
            (span.underline, Self::UNDERLINE),
            (span.strikethrough, Self::STRIKETHROUGH),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(Self::of(span.role), |style, (_, bit)| style.with(bit))
    }

    const fn with(self, bit: u8) -> Self {
        Self {
            modifiers: self.modifiers | bit,
            ..self
        }
    }

    #[must_use]
    pub(crate) const fn bold(self) -> Self {
        self.with(Self::BOLD)
    }

    #[must_use]
    pub(crate) const fn italic(self) -> Self {
        self.with(Self::ITALIC)
    }

    #[must_use]
    pub(crate) const fn underline(self) -> Self {
        self.with(Self::UNDERLINE)
    }

    #[must_use]
    pub(crate) const fn strikethrough(self) -> Self {
        self.with(Self::STRIKETHROUGH)
    }

    /// The style with the text and its background swapped, which is how a selection shows
    /// whatever the theme.
    #[must_use]
    pub(crate) const fn reverse(self) -> Self {
        self.with(Self::REVERSE)
    }

    /// The style on the surface of a card: the background the theme gives cards, if it gives
    /// them one.
    #[must_use]
    pub(crate) const fn on_surface(self) -> Self {
        self.with(Self::SURFACE)
    }

    fn has(self, bit: u8) -> bool {
        self.modifiers & bit != 0
    }

    /// The SGR parameters for this style in `theme`, or `None` when it is plain.
    fn sgr(self, theme: &Theme) -> Option<String> {
        let modifiers = [
            (Self::BOLD, "1"),
            (Self::ITALIC, "3"),
            (Self::UNDERLINE, "4"),
            (Self::STRIKETHROUGH, "9"),
            (Self::REVERSE, "7"),
        ]
        .into_iter()
        .filter(|(bit, _)| self.has(*bit))
        .map(|(_, code)| code.to_owned());
        let surface = if self.has(Self::SURFACE) {
            theme.surface()
        } else {
            None
        };
        let behind = self
            .behind
            .and_then(|colour| theme.paint(colour, Ground::Background));
        let codes: Vec<String> = theme
            .foreground(self.ink)
            .into_iter()
            .chain(modifiers)
            .chain(surface)
            .chain(behind)
            .collect();
        (!codes.is_empty()).then(|| codes.join(";"))
    }
}

/// A run of text in one style. Text is stripped of control characters on the way in, so nothing
/// a model or plugin sends can reach the terminal as an escape sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) text: String,
    pub(crate) style: Style,
}

impl Span {
    pub(crate) fn new(text: &str, style: Style) -> Self {
        Self {
            text: sanitize(text),
            style,
        }
    }

    /// A span a plugin sent.
    pub(crate) fn from_styled(span: &StyledSpan) -> Self {
        Self::new(&span.text, Style::of_span(span))
    }

    pub(crate) fn width(&self) -> usize {
        self.text.width()
    }

    #[cfg(test)]
    fn annotated(&self) -> String {
        let style = self.style;
        let mut tags = Vec::new();
        match style.ink {
            Ink::Role(Role::Text) => {}
            Ink::Role(role) => tags.push(format!("{role:?}").to_lowercase()),
            Ink::Part(part) => tags.push(part.name().to_owned()),
            Ink::Fixed(colour) => tags.push(format!("{colour:?}")),
            Ink::Thumbnail { image, row } => tags.push(format!("thumbnail {image:x} row {row}")),
        }
        if let Some(colour) = style.behind {
            tags.push(format!("on {colour:?}"));
        }
        for (bit, name) in [
            (Style::BOLD, "bold"),
            (Style::ITALIC, "italic"),
            (Style::UNDERLINE, "underline"),
            (Style::STRIKETHROUGH, "strike"),
            (Style::SURFACE, "surface"),
            (Style::REVERSE, "reverse"),
        ] {
            if style.has(bit) {
                tags.push(name.to_owned());
            }
        }
        if tags.is_empty() {
            self.text.clone()
        } else {
            format!("‹{}: {}›", tags.join("+"), self.text)
        }
    }
}

/// What a tab becomes.
const TAB: &str = "    ";

/// `text` without control characters; a tab becomes spaces. Newlines go too: a line break is a
/// decision for whoever builds the [`Line`]s, not something to smuggle into a span.
pub(crate) fn sanitize(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => clean.push_str(TAB),
            c if c.is_control() => {}
            c => clean.push(c),
        }
    }
    clean
}

/// What a line shows besides its text, which takes its shape only once the width the line is
/// wrapped to is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Figure {
    /// A tool-output image, which wrapping turns into a Thumbnail or a line that says what it is.
    Image(Image),
    /// A markdown table, which wrapping lays out to fit.
    Table(Table),
}

/// One logical line: spans, and what continuation rows start with once the line is wrapped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) spans: Vec<Span>,
    /// Starts every row after the first, so a wrapped list item stays under its text.
    pub(crate) hang: Vec<Span>,
    /// The line's background runs to the edge of the terminal.
    pub(crate) fill: bool,
    /// Shown after the spans, its rows after the first starting with the hang.
    pub(crate) figure: Option<Figure>,
    /// What a copy of the row takes in place of the text of its cells; empty when the row
    /// copies as nothing. A Thumbnail's first row copies as what stands in for its image, and
    /// its other rows as nothing.
    pub(crate) copied: Option<String>,
    /// What a click on the row copies, when the row is a copy button: a code block's, which
    /// holds the code as it was written. A selection copies nothing of such a row.
    pub(crate) copy_button: Option<String>,
}

impl Line {
    pub(crate) fn new(spans: Vec<Span>) -> Self {
        Self {
            spans,
            hang: Vec::new(),
            fill: false,
            figure: None,
            copied: None,
            copy_button: None,
        }
    }

    pub(crate) fn blank() -> Self {
        Self::default()
    }

    /// A line that is only `figure`.
    pub(crate) fn figure(figure: Figure) -> Self {
        Self {
            figure: Some(figure),
            ..Self::default()
        }
    }

    /// The same line, showing `figure` after its spans.
    #[must_use]
    pub(crate) fn with_figure(mut self, figure: Option<Figure>) -> Self {
        self.figure = figure;
        self
    }

    /// The same line set in: `lead` before its first row, `hang` before the rows after it.
    #[must_use]
    pub(crate) fn prefixed(mut self, mut lead: Vec<Span>, mut hang: Vec<Span>) -> Self {
        lead.append(&mut self.spans);
        hang.append(&mut self.hang);
        self.spans = lead;
        self.hang = hang;
        self
    }

    /// Whether the line shows nothing: no text and no figure.
    pub(crate) fn is_blank(&self) -> bool {
        self.width() == 0 && self.figure.is_none()
    }

    /// A line a plugin sent.
    pub(crate) fn from_styled(line: &StyledLine) -> Self {
        Self::new(line.spans.iter().map(Span::from_styled).collect())
    }

    pub(crate) fn styled(text: &str, style: Style) -> Self {
        Self::new(vec![Span::new(text, style)])
    }

    pub(crate) fn plain(text: &str) -> Self {
        Self::styled(text, Style::PLAIN)
    }

    /// A rule across `width` columns, in the border's colour.
    pub(crate) fn rule(width: usize) -> Self {
        Self::styled(&"─".repeat(width), Style::part(Part::Border))
    }

    #[must_use]
    pub(crate) fn with_hang(mut self, hang: Vec<Span>) -> Self {
        self.hang = hang;
        self
    }

    /// The line on a card's surface, edge to edge.
    #[must_use]
    pub(crate) fn on_surface(mut self) -> Self {
        for span in self.spans.iter_mut().chain(&mut self.hang) {
            span.style = span.style.on_surface();
        }
        self.fill = true;
        self
    }

    pub(crate) fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }

    /// The text without styling.
    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The line with each styled span marked up as `‹role+modifier: text›`, and the hang, if
    /// any, after it; for snapshots that should show what a line *means*.
    #[cfg(test)]
    pub(crate) fn annotated(&self) -> String {
        use std::fmt::Write;

        let mut out: String = self.spans.iter().map(Span::annotated).collect();
        if !self.hang.is_empty() {
            let hang: String = self.hang.iter().map(|span| span.text.as_str()).collect();
            write!(out, "  ⟵ hang {hang:?}").ok();
        }
        out
    }

    /// The line as the terminal receives it, coloured by `theme`: each styled span sets its style
    /// and resets it, so a row never leaks style into the next.
    pub(crate) fn to_ansi(&self, theme: &Theme) -> String {
        self.spans.iter().fold(String::new(), |mut out, span| {
            match span.style.sgr(theme) {
                Some(codes) if !span.text.is_empty() => {
                    out.push_str("\x1b[");
                    out.push_str(&codes);
                    out.push('m');
                    out.push_str(&span.text);
                    out.push_str("\x1b[0m");
                }
                Some(_) | None => out.push_str(&span.text),
            }
            out
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A theme whose colours are easy to read in SGR.
    fn ansi_theme() -> Theme {
        Theme::truecolour("success = \"green\"\nerror = \"red\"\nsurface = \"bright_black\"")
    }

    #[test]
    fn control_characters_never_reach_a_span() {
        let span = Span::new("a\x1b[31mred\x07\r\n\u{9b}b\x7f", Style::PLAIN);

        assert_eq!(span.text, "a[31mredb");
    }

    #[test]
    fn a_plugins_line_keeps_its_roles_and_modifiers_and_loses_its_escapes() {
        let sent = StyledLine::from(vec![
            StyledSpan::new("ok").role(Role::Success).bold().underline(),
            StyledSpan::new("\x1b[31m red"),
        ]);

        let line = Line::from_styled(&sent);

        assert_eq!(line.text(), "ok[31m red");
        assert_eq!(
            line.to_ansi(&ansi_theme()),
            "\x1b[32;1;4mok\x1b[0m\x1b[38;2;205;214;244m[31m red\x1b[0m"
        );
    }

    #[test]
    fn a_tab_becomes_spaces() {
        assert_eq!(Span::new("a\tb", Style::PLAIN).text, "a    b");
    }

    #[test]
    fn a_styled_span_resets_after_itself() {
        let line = Line::new(vec![
            Span::new("plain ", Style::of(Role::Text)),
            Span::new("loud", Style::of(Role::Error).bold()),
        ]);

        assert_eq!(
            line.to_ansi(&ansi_theme()),
            "\x1b[38;2;205;214;244mplain \x1b[0m\x1b[31;1mloud\x1b[0m"
        );
    }

    #[test]
    fn a_role_the_theme_leaves_to_the_terminal_is_unstyled() {
        let line = Line::styled("hi", Style::PLAIN);

        assert_eq!(line.to_ansi(&Theme::truecolour("text = \"default\"")), "hi");
    }

    #[test]
    fn a_part_is_coloured_by_the_theme_and_modifiers_stay_as_they_were() {
        let line = Line::styled("> ", Style::part(Part::Prompt).bold());

        let themed = Theme::truecolour("prompt = \"#112233\"");

        assert_eq!(line.to_ansi(&themed), "\x1b[38;2;17;34;51;1m> \x1b[0m");
    }

    #[test]
    fn on_a_card_text_has_the_surface_behind_it_and_no_surface_means_no_fill() {
        let line = Line::styled("body", Style::of(Role::Muted)).on_surface();

        assert_eq!(
            line.to_ansi(&Theme::truecolour("muted = 7\nsurface = \"#000001\"")),
            "\x1b[38;5;7;48;2;0;0;1mbody\x1b[0m"
        );
        assert_eq!(
            line.to_ansi(&Theme::truecolour("muted = 7\nsurface = \"default\"")),
            "\x1b[38;5;7mbody\x1b[0m"
        );
    }
}
