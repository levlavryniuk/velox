//! Tool-output images as Thumbnails, drawn by Kitty Unicode placeholders (ADR 0007) or, in
//! foot, by sixel (ADR 0008).
//!
//! Wrapping asks for an image's rows: Thumbnail rows that name the image, or the line that stands
//! in for it on a terminal that cannot draw one. Drawing a frame returns what those rows need:
//! for placeholders, the rows become cells in the colour of the id the image holds, and each
//! image on screen that the terminal has not been sent since the record of what was sent was
//! last cleared goes out first; for sixel, the rows stay blank and each gets its strip of the
//! image, written over it. The rest of the TUI knows nothing of ids or escapes.

mod diacritics;
mod kitty;
mod sixel;

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher, RandomState};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use velox_picture::Picture;
use velox_protocol::Image;

use crate::image;
use crate::style::{Ink, Line, Span, Style};
use crate::theme::Colour;
use crate::wrap::wrap;

/// Whether the terminal draws Thumbnails, and how velox reaches it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GraphicsSupport {
    /// It does not: an image is a line that says what it is.
    #[default]
    None,
    /// It draws Kitty Unicode placeholders, and velox writes to it directly.
    Direct,
    /// It draws them behind tmux, which passes velox's images on to it.
    Tmux,
    /// It draws sixel, and reports the exact pixel size of a cell, as foot does.
    Sixel,
}

/// What a frame needs written for its images.
#[derive(Debug, Default)]
pub(crate) struct Drawing {
    /// Goes out before the rows.
    pub(crate) before: String,
    /// Goes out after the row at the index it is with, whenever that row is written.
    pub(crate) over: Vec<(usize, String)>,
}

/// How many rows a Thumbnail takes at most.
const MOST_ROWS: usize = 12;

/// How many images can hold an id at once: one for each colour of the palette but the first.
const MOST_IDS: usize = 255;

/// The pixel size of a cell when the terminal does not say: twice as tall as it is wide.
const ASSUMED_CELL: (u16, u16) = (8, 16);

/// The images of the conversation as the terminal is to draw them.
pub(crate) struct Graphics {
    support: GraphicsSupport,
    /// The high byte of every id this process gives, so that two processes on one terminal seldom
    /// share one.
    high: u8,
    /// The width and height of a cell in pixels.
    cell: (u16, u16),
    /// The Thumbnails wrapping has made, by the key their rows name them by.
    // shortcut: kept, with a copy of each image, until the conversation is gone (`/new`, `/resume`,
    // exit), boxes of earlier widths included; prune by what the transcript still shows if a
    // long session's memory matters.
    thumbnails: HashMap<u64, Thumbnail>,
    /// Whether each image decodes, by the hash of its bytes.
    decodable: HashMap<u64, bool>,
    /// The images that hold an id: the one at index `n` holds the low byte `n + 1`.
    ids: Vec<Holder>,
    /// The images the terminal has been sent since the record was last cleared.
    sent: HashSet<u64>,
    /// Counts the images drawn, to tell which was drawn least recently.
    clock: u64,
}

/// An image in the box it is drawn in.
struct Thumbnail {
    image: Image,
    columns: usize,
    rows: usize,
    /// The Base64 of the image scaled to the box, once it has been made.
    png: Option<String>,
    /// The sixel strip of each row, once they have been made.
    strips: Option<Vec<String>>,
}

/// An image that holds an id, and when it was last drawn.
struct Holder {
    image: u64,
    drawn: u64,
}

impl Default for Graphics {
    /// For a terminal that draws no Thumbnails.
    fn default() -> Self {
        Self::new(GraphicsSupport::None)
    }
}

impl Graphics {
    pub(crate) fn new(support: GraphicsSupport) -> Self {
        let random = RandomState::new().build_hasher().finish();
        Self {
            support,
            high: u8::try_from(random % 255).unwrap_or(0) + 1,
            cell: ASSUMED_CELL,
            thumbnails: HashMap::new(),
            decodable: HashMap::new(),
            ids: Vec::new(),
            sent: HashSet::new(),
            clock: 0,
        }
    }

    /// Takes the pixel size of a cell, width then height, or that the terminal does not say it.
    pub(crate) fn set_cell(&mut self, cell: Option<(u16, u16)>) {
        let cell = cell
            .filter(|&(width, height)| width > 0 && height > 0)
            .unwrap_or(ASSUMED_CELL);
        if cell != self.cell {
            self.cell = cell;
            for thumbnail in self.thumbnails.values_mut() {
                thumbnail.png = None;
                thumbnail.strips = None;
            }
        }
    }

    /// The rows `line`, which holds `image`, takes at `width`: a Thumbnail after what `line`
    /// holds, or the line that stands in for the image when the terminal cannot draw it.
    pub(crate) fn rows(&mut self, image: &Image, line: &Line, width: usize) -> Vec<Line> {
        let lead = line.width().max(line.hang.iter().map(Span::width).sum());
        let data = hash_of(&image.data);
        let shape = match (self.support, image::dimensions(image)) {
            (GraphicsSupport::None, _) | (_, None) => None,
            (
                GraphicsSupport::Direct | GraphicsSupport::Tmux | GraphicsSupport::Sixel,
                Some(pixels),
            ) => self
                .decodes(data, image)
                .then(|| fit(pixels, width.saturating_sub(lead), self.cell))
                .flatten(),
        };
        let Some((columns, rows)) = shape else {
            return wrap(&image::placeholder(image, line), width);
        };
        let key = hash_of(&(data, columns, rows));
        self.thumbnails.entry(key).or_insert_with(|| Thumbnail {
            image: image.clone(),
            columns,
            rows,
            png: None,
            strips: None,
        });
        let blank = " ".repeat(columns);
        (0..rows)
            .map(|row| {
                let lead = if row == 0 { &line.spans } else { &line.hang };
                let mut drawn =
                    thumbnail_row(lead, &blank, Style::thumbnail(key, row), line.fill, width);
                // A copy of the Thumbnail is what stands in for it, once.
                drawn.copied = Some(if row == 0 {
                    image::caption(image)
                } else {
                    String::new()
                });
                drawn
            })
            .collect()
    }

    /// Whether `image`, whose bytes hash to `data`, decodes: one that does not is the line that
    /// stands in for it rather than a box the terminal is never sent anything for. Each image is
    /// decoded once to find out.
    fn decodes(&mut self, data: u64, image: &Image) -> bool {
        *self
            .decodable
            .entry(data)
            .or_insert_with(|| Picture::from_file(&image.data).is_ok())
    }

    /// What `rows`, which are on screen, need written for their Thumbnails.
    pub(crate) fn draw(&mut self, rows: &mut [Line]) -> Drawing {
        if self.support == GraphicsSupport::Sixel {
            Drawing {
                over: self.strips_over(rows),
                ..Drawing::default()
            }
        } else {
            Drawing {
                before: self.place(rows),
                ..Drawing::default()
            }
        }
    }

    /// The sixel strip of each Thumbnail row of `rows`, at the column its Thumbnail starts in.
    fn strips_over(&mut self, rows: &[Line]) -> Vec<(usize, String)> {
        let mut over = Vec::new();
        for (index, line) in rows.iter().enumerate() {
            let mut column = 1;
            for span in &line.spans {
                if let Ink::Thumbnail { image, row } = span.style.ink {
                    if let Some(strip) = self.strip(image, row) {
                        over.push((index, format!("\x1b[{column}G{strip}")));
                    }
                    break;
                }
                column += span.width();
            }
        }
        over
    }

    /// The sixel strip of row `row` of the Thumbnail `image`.
    fn strip(&mut self, image: u64, row: usize) -> Option<&str> {
        let cell = self.cell;
        let Thumbnail {
            image,
            columns,
            rows,
            strips,
            ..
        } = self.thumbnails.get_mut(&image)?;
        // shortcut: a row's strip is sent again whenever the row is rewritten, as every row of
        // an image is on each step of a scroll; scroll the terminal's region instead if that is
        // slow over a remote connection.
        strips
            .get_or_insert_with(|| {
                scaled(image, *columns, *rows, cell)
                    .and_then(|picture| {
                        let width = usize::try_from(picture.width).ok()?;
                        let rgba = picture.rgba().ok()?;
                        Some(sixel::strips(&rgba, width, cell.1.into()))
                    })
                    .unwrap_or_default()
            })
            .get(row)
            .map(String::as_str)
    }

    /// Makes the Thumbnail cells of `rows` into placeholder cells, and returns what the terminal
    /// has to be sent before them.
    fn place(&mut self, rows: &mut [Line]) -> String {
        let mut sending = String::new();
        for row in rows {
            let mut column = 0;
            let mut current = None;
            for span in &mut row.spans {
                let Ink::Thumbnail { image, row } = span.style.ink else {
                    current = None;
                    continue;
                };
                if current != Some((image, row)) {
                    current = Some((image, row));
                    column = 0;
                }
                let width = span.width();
                let low = self.hold(image, &mut sending);
                span.text = kitty::cells(row, column..column + width, self.high);
                span.style.ink = Ink::Fixed(Colour::Indexed(low));
                column += width;
            }
        }
        sending
    }

    /// Clears the record of what the terminal was sent, which may have lost it: whatever is on
    /// screen is sent again.
    pub(crate) fn forget_sent(&mut self) {
        self.sent.clear();
    }

    /// What frees every image this process gave an id, which it then forgets.
    pub(crate) fn deletes(&mut self) -> String {
        let deletes = (1..=self.ids.len())
            .filter_map(|low| u8::try_from(low).ok())
            .map(|low| kitty::delete(kitty::id(self.high, low), self.tmux()))
            .collect();
        self.ids.clear();
        self.sent.clear();
        self.thumbnails.clear();
        self.decodable.clear();
        deletes
    }

    /// The low byte of the id `image` holds, which it takes now if it holds none, from the image
    /// drawn least recently when all are taken. An image the terminal has not been sent is
    /// added to `sending`.
    fn hold(&mut self, image: u64, sending: &mut String) -> u8 {
        self.clock += 1;
        let index = match self.ids.iter().position(|holder| holder.image == image) {
            Some(index) => index,
            None if self.ids.len() < MOST_IDS => {
                self.ids.push(Holder { image, drawn: 0 });
                self.ids.len() - 1
            }
            None => {
                let index = self
                    .ids
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, holder)| holder.drawn)
                    .map_or(0, |(index, _)| index);
                if let Some(holder) = self.ids.get_mut(index) {
                    self.sent.remove(&holder.image);
                    holder.image = image;
                }
                index
            }
        };
        if let Some(holder) = self.ids.get_mut(index) {
            holder.drawn = self.clock;
        }
        let low = u8::try_from(index + 1).unwrap_or(u8::MAX);
        if self.sent.insert(image) {
            sending.push_str(&self.transmit(image, low));
        }
        low
    }

    /// What sends `image`, scaled to its box, as the id whose low byte is `low`.
    fn transmit(&mut self, image: u64, low: u8) -> String {
        let (cell, tmux, id) = (self.cell, self.tmux(), kitty::id(self.high, low));
        let Some(thumbnail) = self.thumbnails.get_mut(&image) else {
            return String::new();
        };
        let Thumbnail {
            image,
            columns,
            rows,
            png,
            ..
        } = thumbnail;
        let png = png.get_or_insert_with(|| {
            scaled(image, *columns, *rows, cell)
                .map_or_default(|picture| STANDARD.encode(picture.png))
        });
        if png.is_empty() {
            return String::new();
        }
        kitty::transmit(id, *columns, *rows, png, tmux)
    }

    fn tmux(&self) -> bool {
        self.support == GraphicsSupport::Tmux
    }
}

/// `image` scaled to a box of `columns` × `rows` cells of `cell` pixels; `None` when the image
/// does not decode.
fn scaled(image: &Image, columns: usize, rows: usize, cell: (u16, u16)) -> Option<Picture> {
    let pixels = |cells: usize, side: u16| u32::try_from(cells).ok()?.checked_mul(side.into());
    let picture = Picture::from_file(&image.data).ok()?;
    picture
        .fitted(pixels(columns, cell.0)?, pixels(rows, cell.1)?)
        .ok()
}

/// The box, in columns and rows, that an image of `pixels` is drawn in, with `room` columns to
/// spare and cells of `cell` pixels: at most [`MOST_ROWS`] tall, the shape of the image, and
/// never more cells than its pixels fill. `None` when there is no room.
fn fit(pixels: (usize, usize), room: usize, cell: (u16, u16)) -> Option<(usize, usize)> {
    let room = room.min(kitty::MOST_CELLS);
    if room == 0 {
        return None;
    }
    let (width, height) = (pixels.0.max(1), pixels.1.max(1));
    let (cell_width, cell_height) = (usize::from(cell.0), usize::from(cell.1));
    let (most_width, most_height) = (room * cell_width, MOST_ROWS * cell_height);
    // Scaled down to fit, by whichever side is the tighter fit, and never up.
    let (width, height) = if width <= most_width && height <= most_height {
        (width, height)
    } else if width * most_height >= height * most_width {
        (most_width, (height * most_width).div_ceil(width))
    } else {
        ((width * most_height).div_ceil(height), most_height)
    };
    Some((
        width.div_ceil(cell_width).clamp(1, room),
        height.div_ceil(cell_height).clamp(1, MOST_ROWS),
    ))
}

/// What rows name a Thumbnail by, and what tells images apart: a hash of the image's bytes,
/// with the box it is drawn in for a Thumbnail.
fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A row of a Thumbnail: `lead`, then `text` in `style`, padded with a card's surface to `width`
/// when `fill` is set.
fn thumbnail_row(lead: &[Span], text: &str, style: Style, fill: bool, width: usize) -> Line {
    let style = if fill { style.on_surface() } else { style };
    let mut spans = lead.to_vec();
    spans.push(Span::new(text, style));
    let mut row = Line::new(spans);
    if fill {
        let padding = " ".repeat(width.saturating_sub(row.width()));
        row.spans
            .push(Span::new(&padding, Style::PLAIN.on_surface()));
        row.fill = true;
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: (u16, u16) = (10, 20);

    #[test]
    fn a_large_image_fits_twelve_rows_in_its_own_shape() {
        assert_eq!(fit((800, 600), 100, CELL), Some((32, 12)));
    }

    #[test]
    fn a_wide_image_fits_the_room() {
        assert_eq!(fit((2000, 100), 50, CELL), Some((50, 2)));
    }

    #[test]
    fn a_small_image_is_never_drawn_larger_than_its_pixels() {
        assert_eq!(fit((25, 30), 100, CELL), Some((3, 2)));
        assert_eq!(fit((1, 1), 100, CELL), Some((1, 1)));
    }

    #[test]
    fn no_room_is_no_thumbnail() {
        assert_eq!(fit((100, 100), 0, CELL), None);
    }

    #[test]
    fn the_box_takes_no_more_columns_than_a_placeholder_can_number() {
        let (columns, _) = fit((100_000, 10), 1_000, CELL).unwrap();

        assert_eq!(columns, kitty::MOST_CELLS);
    }

    fn png(width: u32, height: u32) -> Image {
        let rgba = vec![200; (width * height * 4) as usize];
        Image {
            data: Picture::from_rgba(width, height, rgba).unwrap().png,
        }
    }

    fn graphics(support: GraphicsSupport) -> Graphics {
        let mut graphics = Graphics::new(support);
        graphics.set_cell(Some(CELL));
        graphics
    }

    fn drawn(graphics: &mut Graphics, image: &Image) -> (String, Vec<Line>) {
        let mut rows = graphics.rows(image, &Line::default(), 40);
        let sent = graphics.draw(&mut rows).before;
        (sent, rows)
    }

    #[test]
    fn without_support_an_image_is_the_line_that_stands_in_for_it() {
        let rows = graphics(GraphicsSupport::None).rows(&png(30, 20), &Line::default(), 40);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text(), "[image png 30×20]");
    }

    #[test]
    fn a_thumbnail_narrower_than_its_caption_copies_as_the_whole_caption_once() {
        let rows = graphics(GraphicsSupport::Direct).rows(&png(20, 40), &Line::default(), 40);

        let texts: Vec<String> = rows.iter().map(Line::text).collect();
        assert_eq!(texts, ["  ", "  "]);
        let copied: Vec<Option<&str>> = rows.iter().map(|row| row.copied.as_deref()).collect();
        assert_eq!(copied, [Some("[image png 20×40]"), Some("")]);
    }

    #[test]
    fn an_image_that_does_not_decode_is_the_line_that_stands_in_for_it() {
        let mut broken = png(30, 20).data;
        broken.truncate(broken.len() / 2);

        let rows =
            graphics(GraphicsSupport::Direct).rows(&Image { data: broken }, &Line::default(), 40);

        let texts: Vec<String> = rows.iter().map(Line::text).collect();
        assert_eq!(texts, ["[image png 30×20]"]);
    }

    #[test]
    fn drawn_rows_are_placeholders_in_the_colour_of_the_id_sent_before_them() {
        let mut graphics = graphics(GraphicsSupport::Direct);

        let (sent, rows) = drawn(&mut graphics, &png(20, 40));

        let id = kitty::id(graphics.high, 1);
        assert!(
            sent.starts_with(&format!("\x1b_Ga=T,U=1,f=100,q=2,i={id},c=2,r=2,m=0;")),
            "{sent:?}"
        );
        assert_eq!(rows[1].spans[0].text, kitty::cells(1, 0..2, graphics.high));
        assert_eq!(rows[1].spans[0].style.ink, Ink::Fixed(Colour::Indexed(1)));
    }

    #[test]
    fn an_image_is_sent_once_until_the_record_is_cleared() {
        let mut graphics = graphics(GraphicsSupport::Direct);
        let image = png(20, 20);
        drawn(&mut graphics, &image);

        assert_eq!(drawn(&mut graphics, &image).0, "");

        graphics.forget_sent();
        assert_ne!(drawn(&mut graphics, &image).0, "");
    }

    #[test]
    fn when_ids_run_out_the_image_drawn_least_recently_gives_its_id_up() {
        let mut graphics = graphics(GraphicsSupport::Direct);
        let images: Vec<Image> = (1..=256).map(|width| png(width, 1)).collect();
        for image in &images[..MOST_IDS] {
            drawn(&mut graphics, image);
        }
        drawn(&mut graphics, &images[0]);

        let (sent, rows) = drawn(&mut graphics, &images[MOST_IDS]);

        let second = kitty::id(graphics.high, 2);
        assert!(sent.contains(&format!("i={second},")), "{sent:?}");
        assert_eq!(rows[0].spans[0].style.ink, Ink::Fixed(Colour::Indexed(2)));
        let (again, _) = drawn(&mut graphics, &images[1]);
        assert_ne!(again, "", "the image that gave its id up is sent again");
    }

    #[test]
    fn sixel_rows_stay_blank_and_each_gets_its_strip_where_the_thumbnail_starts() {
        let mut graphics = graphics(GraphicsSupport::Sixel);
        let mut lead = Line::new(vec![Span::new("| ", Style::PLAIN)]);
        lead.hang.clone_from(&lead.spans);
        let mut rows = graphics.rows(&png(20, 40), &lead, 40);
        let blank = rows.clone();

        let drawing = graphics.draw(&mut rows);

        assert_eq!(rows, blank);
        assert_eq!(drawing.before, "");
        let starts: Vec<(usize, bool)> = drawing
            .over
            .iter()
            .map(|(row, strip)| (*row, strip.starts_with("\x1b[3G\x1bP0;1q\"1;1;20;20#")))
            .collect();
        assert_eq!(starts, [(0, true), (1, true)]);
    }

    #[test]
    fn deleting_frees_every_id_given() {
        let mut graphics = graphics(GraphicsSupport::Tmux);
        drawn(&mut graphics, &png(1, 1));
        drawn(&mut graphics, &png(2, 1));

        let deletes = graphics.deletes();

        for low in [1, 2] {
            let id = kitty::id(graphics.high, low);
            assert!(deletes.contains(&format!("i={id},")), "{deletes:?}");
        }
        assert_eq!(deletes.matches("\x1bPtmux;").count(), 2);
        assert_eq!(graphics.deletes(), "");
    }
}
