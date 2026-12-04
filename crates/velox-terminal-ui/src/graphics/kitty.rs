//! The Kitty graphics protocol, as far as Thumbnails use it: sending an image to be drawn by
//! Unicode placeholders, deleting it, and the placeholder cells themselves.

use std::fmt::Write as _;

use super::diacritics::DIACRITICS;

/// The character every placeholder cell is.
const PLACEHOLDER: char = '\u{10EEEE}';

/// How much of an image's Base64 goes in one escape sequence.
const CHUNK: usize = 4096;

/// How many rows or columns a placeholder can number.
pub(super) const MOST_CELLS: usize = DIACRITICS.len();

/// The image id the terminal knows an image by: the low byte is the colour of its cells, the
/// high byte their third mark.
pub(super) fn id(high: u8, low: u8) -> u32 {
    (u32::from(high) << 24) | u32::from(low)
}

/// Sends the PNG whose Base64 is `png`, as image `id`, to be drawn in a box of `columns` ×
/// `rows` cells wherever placeholder cells name it. `tmux` passes each sequence through tmux.
pub(super) fn transmit(id: u32, columns: usize, rows: usize, png: &str, tmux: bool) -> String {
    let chunks: Vec<&str> = png
        .as_bytes()
        .chunks(CHUNK)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect();
    let last = chunks.len().saturating_sub(1);
    let mut out = String::new();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index < last);
        let keys = if index == 0 {
            format!("a=T,U=1,f=100,q=2,i={id},c={columns},r={rows},m={more}")
        } else {
            format!("q=2,m={more}")
        };
        out.push_str(&passed(&format!("\x1b_G{keys};{chunk}\x1b\\"), tmux));
    }
    out
}

/// Frees image `id` and its data in the terminal.
pub(super) fn delete(id: u32, tmux: bool) -> String {
    passed(&format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"), tmux)
}

/// `sequence`, wrapped for tmux to pass on to the terminal when `tmux` says so.
fn passed(sequence: &str, tmux: bool) -> String {
    if tmux {
        format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
    } else {
        sequence.to_owned()
    }
}

/// The placeholder cells of row `row`, columns `columns`, of the image whose id has `high` for
/// its high byte. Every cell carries all three marks, so that each draws right on its own,
/// however much of the row a multiplexer redraws.
pub(super) fn cells(row: usize, columns: std::ops::Range<usize>, high: u8) -> String {
    let mark = |index: usize| DIACRITICS.get(index).copied().unwrap_or(DIACRITICS[0]);
    columns.fold(String::new(), |mut text, column| {
        write!(
            text,
            "{PLACEHOLDER}{}{}{}",
            mark(row),
            mark(column),
            mark(usize::from(high))
        )
        .ok();
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_the_high_byte_over_the_low_one() {
        assert_eq!(id(2, 7), (2 << 24) | 7);
    }

    #[test]
    fn a_small_image_goes_in_one_sequence_that_says_where_it_is_drawn() {
        assert_eq!(
            transmit(9, 4, 2, "AAAA", false),
            "\x1b_Ga=T,U=1,f=100,q=2,i=9,c=4,r=2,m=0;AAAA\x1b\\"
        );
    }

    #[test]
    fn a_large_one_goes_in_chunks_and_only_the_first_says_what_it_is() {
        let png = "A".repeat(CHUNK * 2 + 10);

        let sent = transmit(9, 4, 2, &png, false);

        let sequences: Vec<&str> = sent.split_inclusive("\x1b\\").collect();
        assert_eq!(sequences.len(), 3);
        assert!(sequences[0].starts_with("\x1b_Ga=T,U=1,f=100,q=2,i=9,c=4,r=2,m=1;AAAA"));
        assert!(sequences[1].starts_with("\x1b_Gq=2,m=1;AAAA"));
        assert_eq!(
            sequences[2],
            format!("\x1b_Gq=2,m=0;{}\x1b\\", "A".repeat(10))
        );
        let payload: usize = sequences
            .iter()
            .map(|sequence| sequence.split_once(';').unwrap().1.len() - 2)
            .sum();
        assert_eq!(payload, png.len());
    }

    #[test]
    fn under_tmux_each_sequence_is_passed_through_with_its_escapes_doubled() {
        assert_eq!(
            delete(9, true),
            "\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=9,q=2\x1b\x1b\\\x1b\\"
        );
        let png = "A".repeat(CHUNK + 1);
        assert_eq!(
            transmit(9, 1, 1, &png, true).matches("\x1bPtmux;").count(),
            2
        );
    }

    #[test]
    fn a_cell_is_the_placeholder_with_its_row_column_and_high_byte_marks() {
        assert_eq!(
            cells(1, 0..2, 3),
            "\u{10EEEE}\u{030D}\u{0305}\u{0310}\u{10EEEE}\u{030D}\u{030D}\u{0310}"
        );
    }
}
