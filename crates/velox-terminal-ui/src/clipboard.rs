//! The system clipboard, as far as the TUI reads it: an image to attach to the draft.

use velox_picture::Picture;

/// Where the TUI reads an image from. It may block: the TUI asks from a thread of its own, and
/// gives up on an answer that takes too long.
pub trait Clipboard: Send + Sync {
    /// The image on the clipboard, as the model gets it; `None` when there is none, or when the
    /// clipboard cannot be read.
    fn image(&self) -> Option<Picture>;
}

/// The clipboard of the desktop velox runs on: Wayland, X11 or macOS.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClipboard;

impl Clipboard for SystemClipboard {
    fn image(&self) -> Option<Picture> {
        let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
        let (width, height) = (
            u32::try_from(image.width).ok()?,
            u32::try_from(image.height).ok()?,
        );
        Picture::from_rgba(width, height, image.bytes.into_owned()).ok()
    }
}
