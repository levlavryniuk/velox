//! Tool-output images, as the line that stands in for them.
//!
//! The TUI scrolls its conversation itself, redrawing every row it moves, and a graphics-protocol
//! image cannot be redrawn that way without sending it again: so an image is a line that says
//! what it is.

use velox_protocol::Image;

use crate::style::{Line, Role, Span, Style};

/// The line that shows `image` after what `lead` holds, on a card's surface if `lead` is.
pub(crate) fn placeholder(image: &Image, lead: &Line) -> Line {
    let (width, height) = dimensions(image).unwrap_or((800, 600));
    let mut line = lead.clone();
    line.figure = None;
    line.spans.push(Span::new(
        &format!("[image png {width}×{height}]"),
        Style::of(Role::Muted),
    ));
    line
}

fn dimensions(image: &Image) -> Option<(usize, usize)> {
    let size = imagesize::blob_size(&image.data).ok()?;
    (size.width > 0 && size.height > 0).then_some((size.width as usize, size.height as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Figure;

    fn unreadable() -> Image {
        Image {
            data: vec![0x89, b'P', b'N', b'G'],
        }
    }

    #[test]
    fn an_image_shows_as_its_dimensions_and_a_default_when_they_cannot_be_read() {
        let line = placeholder(&unreadable(), &Line::default());

        assert_eq!(line.text(), "[image png 800×600]");
        assert_eq!(line.figure, None);
    }

    #[test]
    fn it_follows_what_the_line_before_it_holds_and_stays_on_the_cards_surface() {
        let lead = Line::new(vec![Span::new("   ", Style::PLAIN)])
            .with_figure(Some(Figure::Image(unreadable())))
            .on_surface();

        let line = placeholder(&unreadable(), &lead);

        assert_eq!(line.text(), "   [image png 800×600]");
        assert!(line.fill);
    }
}
