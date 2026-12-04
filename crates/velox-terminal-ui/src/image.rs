//! Tool-output images, as the line that stands in for them: in every text view, and on a
//! terminal that cannot draw a Thumbnail.

use velox_protocol::Image;

use crate::style::{Line, Role, Span, Style};

/// The line that shows `image` after what `lead` holds, on a card's surface if `lead` is.
pub(crate) fn placeholder(image: &Image, lead: &Line) -> Line {
    let mut line = lead.clone();
    line.figure = None;
    line.spans
        .push(Span::new(&caption(image), Style::of(Role::Muted)));
    line
}

/// What stands in for `image`: its kind and its size in pixels.
pub(crate) fn caption(image: &Image) -> String {
    let (width, height) = dimensions(image).unwrap_or((800, 600));
    format!("[image png {width}×{height}]")
}

/// The width and height of `image` in pixels, when its header says.
pub(crate) fn dimensions(image: &Image) -> Option<(usize, usize)> {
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
