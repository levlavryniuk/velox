//! Terminal image rendering for tool output.

use std::env;
use std::fmt::Write as _;

use base64::{Engine, engine::general_purpose::STANDARD};
use velox_protocol::Image;

use crate::style::Line;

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
    pub(crate) fn detect() -> Self {
        let term = env::var("TERM").unwrap_or_default().to_lowercase();
        let program = env::var("TERM_PROGRAM").unwrap_or_default().to_lowercase();
        if env::var_os("TMUX").is_some() || term.starts_with("tmux") || term.starts_with("screen") {
            return Self::None;
        }
        if env::var_os("KITTY_WINDOW_ID").is_some()
            || matches!(program.as_str(), "kitty" | "ghostty")
            || term.contains("ghostty")
        {
            return Self::Kitty;
        }
        if env::var_os("ITERM_SESSION_ID").is_some() || program == "iterm.app" {
            return Self::Iterm2;
        }
        Self::None
    }
}

pub(crate) fn render(image: &Image, width: usize, protocol: Protocol) -> Vec<Line> {
    let (pixels_wide, pixels_high) = dimensions(image).unwrap_or((800, 600));
    let fallback = || Line::plain(&format!("[image png {pixels_wide}×{pixels_high}]"));
    let columns = width.saturating_sub(2).clamp(1, MAX_WIDTH);
    let rows = pixels_high
        .saturating_mul(columns)
        .div_ceil(pixels_wide.saturating_mul(CELL_ASPECT))
        .max(1);
    let encoded = STANDARD.encode(&image.data);
    let sequence = match protocol {
        Protocol::Kitty => kitty(&encoded, columns, rows),
        Protocol::Iterm2 => iterm2(&encoded, columns, rows),
        Protocol::None => return vec![fallback()],
    };
    std::iter::once(Line::raw(sequence))
        .chain(std::iter::repeat_with(Line::blank).take(rows.saturating_sub(1)))
        .collect()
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

    #[test]
    fn unsupported_terminals_show_the_image_dimensions() {
        let image = Image {
            data: vec![0x89, b'P', b'N', b'G'],
        };

        let lines = render(&image, 80, Protocol::None);

        assert_eq!(lines[0].text(), "[image png 800×600]");
    }
}
