//! Terminal image rendering for tool output.

use std::env;
use std::fmt::Write as _;

use base64::{Engine, engine::general_purpose::STANDARD};
use velox_protocol::Image;

use crate::style::{Line, Role, Span, Style};
use crate::theme::Theme;

const MAX_WIDTH: usize = 60;
const CELL_ASPECT: usize = 2;
const KITTY_CHUNK: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Kitty,
    Iterm2,
    None,
}

impl Protocol {
    /// The graphics protocol the terminal this process runs in speaks, told from its
    /// environment the way pi does. A multiplexer in between (tmux, screen) is not trusted to
    /// pass graphics through; the terminal's own variables count even when another program
    /// sets `TERM_PROGRAM`.
    pub(crate) fn detect() -> Self {
        Self::from_env(|name| env::var(name).ok())
    }

    fn from_env(var: impl Fn(&str) -> Option<String>) -> Self {
        let lower = |name: &str| var(name).unwrap_or_default().to_lowercase();
        let (term, program) = (lower("TERM"), lower("TERM_PROGRAM"));
        let has = |name: &str| var(name).is_some();
        if has("TMUX") || term.starts_with("tmux") || term.starts_with("screen") {
            return Self::None;
        }
        let speaks_kitty = has("KITTY_WINDOW_ID")
            || has("GHOSTTY_RESOURCES_DIR")
            || has("WEZTERM_PANE")
            || has("WARP_SESSION_ID")
            || has("WARP_TERMINAL_SESSION_UUID")
            || term.contains("ghostty")
            || matches!(
                program.as_str(),
                "kitty" | "ghostty" | "wezterm" | "warpterminal"
            );
        if speaks_kitty {
            Self::Kitty
        } else if has("ITERM_SESSION_ID") || program == "iterm.app" {
            Self::Iterm2
        } else {
            Self::None
        }
    }
}

/// The rows that show `image` after what `lead` holds, in as many columns as fit in `width`.
/// The graphics go on the first row and the rows below it are blank. On a card's surface, as
/// `lead` says, every row is filled with the surface to the full width, so the image sits in
/// the card rather than on top of it. Without graphics support the one row says what the image
/// is.
pub(crate) fn render(
    image: &Image,
    lead: &Line,
    width: usize,
    protocol: Protocol,
    theme: &Theme,
) -> Vec<Line> {
    let (pixels_wide, pixels_high) = dimensions(image).unwrap_or((800, 600));
    let columns = width.saturating_sub(lead.width() + 1).clamp(1, MAX_WIDTH);
    let rows = pixels_high
        .saturating_mul(columns)
        .div_ceil(pixels_wide.saturating_mul(CELL_ASPECT))
        .max(1);
    let encoded = STANDARD.encode(&image.data);
    let sequence = match protocol {
        Protocol::Kitty => kitty(&encoded, columns, rows),
        Protocol::Iterm2 => iterm2(&encoded, columns, rows),
        Protocol::None => {
            let mut placeholder = lead.clone();
            placeholder.spans.push(Span::new(
                &format!("[image png {pixels_wide}×{pixels_high}]"),
                Style::of(Role::Muted),
            ));
            return vec![surfaced(placeholder, width)];
        }
    };
    let remainder = surfaced(
        Line::blank().with_fill(lead.fill),
        width - lead.width().min(width),
    );
    let first = format!(
        "{}{sequence}{}",
        lead.to_ansi(theme),
        remainder.to_ansi(theme)
    );
    let blank = surfaced(Line::blank().with_fill(lead.fill), width);
    std::iter::once(Line::raw(first))
        .chain(std::iter::repeat_n(blank, rows.saturating_sub(1)))
        .collect()
}

/// `line` padded to `width` with the card's surface, when it is on it.
fn surfaced(mut line: Line, width: usize) -> Line {
    if line.fill {
        let padding = " ".repeat(width.saturating_sub(line.width()));
        line.spans
            .push(Span::new(&padding, Style::PLAIN.on_surface()));
    }
    line
}

fn dimensions(image: &Image) -> Option<(usize, usize)> {
    let size = imagesize::blob_size(&image.data).ok()?;
    (size.width > 0 && size.height > 0).then_some((size.width as usize, size.height as usize))
}

fn kitty(data: &str, columns: usize, rows: usize) -> String {
    let params = format!("a=T,f=100,q=2,C=1,c={columns},r={rows}");
    if data.len() <= KITTY_CHUNK {
        return format!("\x1b_G{params};{data}\x1b\\");
    }
    let mut encoded = String::new();
    for (index, chunk) in data.as_bytes().chunks(KITTY_CHUNK).enumerate() {
        let more = usize::from((index + 1) * KITTY_CHUNK < data.len());
        let chunk = std::str::from_utf8(chunk).unwrap_or_default();
        if index == 0 {
            write!(encoded, "\x1b_G{params},m={more};{chunk}\x1b\\").ok();
        } else {
            write!(encoded, "\x1b_Gm={more};{chunk}\x1b\\").ok();
        }
    }
    encoded
}

fn iterm2(data: &str, columns: usize, rows: usize) -> String {
    format!(
        "\x1b]1337;File=inline=1;width={columns};height={rows};preserveAspectRatio=1:{data}\x07"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A theme that leaves text to the terminal and fills cards with bright black.
    fn theme() -> Theme {
        Theme::truecolour("text = \"default\"\nsurface = \"bright_black\"")
    }

    #[test]
    fn kitty_output_has_protocol_parameters_and_base64_payload() {
        let output = kitty("cG5n", 20, 5);

        assert_eq!(output, "\x1b_Ga=T,f=100,q=2,C=1,c=20,r=5;cG5n\x1b\\");
    }

    #[test]
    fn iterm2_output_has_protocol_parameters_and_base64_payload() {
        let output = iterm2("cG5n", 20, 5);

        assert_eq!(
            output,
            "\x1b]1337;File=inline=1;width=20;height=5;preserveAspectRatio=1:cG5n\x07"
        );
    }

    fn detected(vars: &[(&str, &str)]) -> Protocol {
        Protocol::from_env(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn ghostty_is_recognised_even_when_another_program_names_itself_in_term_program() {
        let behind_a_multiplexer = [
            ("TERM", "xterm-256color"),
            ("TERM_PROGRAM", "herdr"),
            ("GHOSTTY_RESOURCES_DIR", "/usr/share/ghostty"),
        ];

        assert_eq!(detected(&behind_a_multiplexer), Protocol::Kitty);
        assert_eq!(detected(&[("TERM", "xterm-ghostty")]), Protocol::Kitty);
        assert_eq!(detected(&[("TERM_PROGRAM", "iTerm.app")]), Protocol::Iterm2);
    }

    #[test]
    fn tmux_and_unknown_terminals_get_the_placeholder() {
        assert_eq!(
            detected(&[("TMUX", "/tmp/tmux"), ("GHOSTTY_RESOURCES_DIR", "/x")]),
            Protocol::None
        );
        assert_eq!(detected(&[("TERM", "xterm-256color")]), Protocol::None);
    }

    fn unreadable() -> Image {
        Image {
            data: vec![0x89, b'P', b'N', b'G'],
        }
    }

    /// What a card puts before an image: a space, then the indent, on the surface.
    fn card_lead() -> Line {
        Line::new(vec![Span::new("   ", Style::PLAIN)])
            .with_image(None)
            .on_surface()
    }

    #[test]
    fn unsupported_terminals_show_the_image_dimensions() {
        let lines = render(
            &unreadable(),
            &Line::default(),
            80,
            Protocol::None,
            &theme(),
        );

        assert_eq!(lines[0].text(), "[image png 800×600]");
    }

    #[test]
    fn on_a_card_every_row_of_the_image_is_the_surface_to_the_full_width() {
        let rows = render(&unreadable(), &card_lead(), 20, Protocol::Kitty, &theme());

        let surface = "\x1b[100m";
        let first = rows[0].to_ansi(&theme());
        assert!(
            first.starts_with(&format!("{surface}   \x1b[0m\x1b_Ga=T")),
            "{first:?}"
        );
        assert!(
            first.ends_with(&format!("{surface}{}\x1b[0m", " ".repeat(17))),
            "{first:?}"
        );
        assert!(rows.len() > 1);
        for row in &rows[1..] {
            assert_eq!(
                row.to_ansi(&theme()),
                format!("{surface}{}\x1b[0m", " ".repeat(20))
            );
        }
    }

    #[test]
    fn the_image_is_drawn_after_the_lead_and_off_a_card_the_rows_are_plain() {
        let lead = Line::new(vec![Span::new("  ", Style::PLAIN)]);

        let rows = render(&unreadable(), &lead, 20, Protocol::Kitty, &theme());

        assert!(rows[0].to_ansi(&theme()).starts_with("  \x1b_Ga=T"));
        assert_eq!(rows[1].to_ansi(&theme()), "");
    }

    #[test]
    fn the_placeholder_on_a_card_is_filled_too() {
        let rows = render(&unreadable(), &card_lead(), 40, Protocol::None, &theme());

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].width(), 40);
        assert!(rows[0].text().trim_end().ends_with("[image png 800×600]"));
    }
}
