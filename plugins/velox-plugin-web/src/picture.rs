//! An image the page served: stored as it came, for `read` to show.

use std::path::Path;

use crate::document::Provenance;

/// The kinds of image `read` can show the model.
const READABLE: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

/// What is told of a downloaded image. The image itself goes to the store untouched, with no
/// provenance line inside it, so the line is in the reply only.
pub(crate) struct Picture {
    provenance: Provenance,
    media_type: String,
    size: usize,
}

impl Picture {
    pub(crate) fn new(provenance: Provenance, media_type: &str, size: usize) -> Self {
        Self {
            provenance,
            media_type: media_type.to_owned(),
            size,
        }
    }

    pub(crate) fn media_type(&self) -> &str {
        &self.media_type
    }

    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// The extension a stored file of this image has.
    pub(crate) fn extension(&self) -> &'static str {
        match self.media_type.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/svg+xml" => "svg",
            "image/avif" => "avif",
            "image/bmp" => "bmp",
            _ => "img",
        }
    }

    /// What the model reads: what the image is, where it is stored, and how to look at it.
    pub(crate) fn reply(&self, path: &Path) -> String {
        let how = if READABLE.contains(&self.media_type.as_str()) {
            "Look at it with `read`."
        } else {
            "`read` cannot show this kind of image."
        };
        format!(
            "{}\n\nImage: {}, {} bytes.\nStored at: {}\n{how}\n",
            self.provenance,
            self.media_type,
            self.size,
            path.display(),
        )
    }
}
