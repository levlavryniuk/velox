//! Sixel, as far as Thumbnails use it: an image cut into strips one row of cells high, each
//! drawn over the blank cells of its row, so that rows scroll, redraw and erase as text does.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use color_quant::NeuQuant;

/// The most colours an image is drawn in.
const COLOURS: usize = 256;

/// How many pixels [`NeuQuant`] skips between those it learns from: 1 is the best and slowest.
const SAMPLING: i32 = 10;

/// How many rows of pixels one line of sixels draws.
const BAND: usize = 6;

/// The `width` pixels wide image whose pixels `rgba` holds, as sixel strips `high` pixels tall,
/// from the top. A pixel less than half opaque is left as the terminal's background.
pub(super) fn strips(rgba: &[u8], width: usize, high: usize) -> Vec<String> {
    if width == 0 || high == 0 {
        return Vec::new();
    }
    let quantizer = NeuQuant::new(SAMPLING, COLOURS, rgba);
    let palette = quantizer.color_map_rgb();
    let pixels: Vec<Option<u8>> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| {
            let [.., alpha] = *pixel;
            (alpha >= 128).then(|| u8::try_from(quantizer.index_of(pixel)).unwrap_or(0))
        })
        .collect();
    pixels
        .chunks(width * high)
        .map(|strip| encode(strip, width, &palette))
        .collect()
}

/// The sixel sequence of `pixels`, rows of `width` indices into `palette`, three bytes a colour.
fn encode(pixels: &[Option<u8>], width: usize, palette: &[u8]) -> String {
    // P2 = 1 leaves unset pixels as they are; the raster attributes give square pixels and the
    // exact size, which keeps a strip within its row.
    let mut out = format!("\x1bP0;1q\"1;1;{width};{}", pixels.len() / width);
    let used: BTreeSet<u8> = pixels.iter().flatten().copied().collect();
    let colours = palette.as_chunks::<3>().0;
    for colour in used {
        if let Some(rgb) = colours.get(usize::from(colour)) {
            let [red, green, blue] = rgb.map(|channel| (u32::from(channel) * 100 + 127) / 255);
            write!(out, "#{colour};2;{red};{green};{blue}").ok();
        }
    }
    for (index, band) in pixels.chunks(width * BAND).enumerate() {
        if index > 0 {
            out.push('-');
        }
        encode_band(&mut out, band, width);
    }
    out.push_str("\x1b\\");
    out
}

/// One line of sixels for each colour in `band`, each drawn over the one before.
fn encode_band(out: &mut String, band: &[Option<u8>], width: usize) {
    let mut lines: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    for (row, pixels) in band.chunks(width).enumerate() {
        for (column, colour) in pixels.iter().enumerate() {
            let Some(colour) = colour else { continue };
            let line = lines.entry(*colour).or_insert_with(|| vec![0; width]);
            if let Some(bits) = line.get_mut(column) {
                *bits |= 1 << row;
            }
        }
    }
    for (index, (colour, line)) in lines.iter().enumerate() {
        if index > 0 {
            out.push('$');
        }
        write!(out, "#{colour}").ok();
        // What is left unset at the end of a line is left out.
        let mut runs: Vec<&[u8]> = line.chunk_by(|a, b| a == b).collect();
        runs.pop_if(|run| run.first() == Some(&0));
        for run in runs {
            let sixel = char::from(b'?' + run.first().copied().unwrap_or(0));
            if run.len() > 3 {
                write!(out, "!{}{sixel}", run.len()).ok();
            } else {
                out.extend(std::iter::repeat_n(sixel, run.len()));
            }
        }
    }
    // Foot rounds the height up to whole bands unless the last band draws something, if only
    // nothing: the strip would then reach into the next row.
    if lines.is_empty() {
        out.push('?');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_is_a_line_of_bits_for_each_colour_with_long_runs_counted() {
        let width = 5;
        let mut pixels = vec![Some(0); width * 2];
        pixels[width + 4] = Some(1);

        let sixel = encode(&pixels, width, &[255, 0, 0, 0, 0, 255]);

        assert_eq!(
            sixel,
            "\x1bP0;1q\"1;1;5;2#0;2;100;0;0#1;2;0;0;100#0!4B@$#1!4?A\x1b\\"
        );
    }

    #[test]
    fn a_band_with_nothing_opaque_still_draws_so_that_the_strip_keeps_its_height() {
        let mut pixels = vec![Some(0); 6];
        pixels.extend([None]);

        let sixel = encode(&pixels, 1, &[0, 0, 0]);

        assert_eq!(sixel, "\x1bP0;1q\"1;1;1;7#0;2;0;0;0#0~-?\x1b\\");
    }

    #[test]
    fn an_image_is_cut_into_strips_of_a_row_each_the_last_as_tall_as_what_is_left() {
        let rgba = [200; 3 * 45 * 4];

        let strips = strips(&rgba, 3, 20);

        let sizes: Vec<&str> = strips
            .iter()
            .filter_map(|strip| strip.split('#').next())
            .collect();
        assert_eq!(
            sizes,
            [
                "\x1bP0;1q\"1;1;3;20",
                "\x1bP0;1q\"1;1;3;20",
                "\x1bP0;1q\"1;1;3;5"
            ]
        );
    }
}
