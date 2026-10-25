//! Image files, which `read` hands to the model as PNG.

use std::io::Cursor;

use image::imageops::FilterType;
use image::{ImageError, ImageFormat};

/// The longest side of the image the model gets. Providers scale larger images down themselves,
/// so sending the pixels only costs bytes.
const MAX_SIDE: u32 = 1568;

/// An image file, ready for the model.
pub(crate) struct Picture {
    pub(crate) png: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The size of the file's own image, which differs from the size above when it was scaled
    /// down.
    pub(crate) original: (u32, u32),
}

impl Picture {
    /// Whether `bytes` begin like an image of a kind that can be read.
    pub(crate) fn is_readable(bytes: &[u8]) -> bool {
        matches!(
            image::guess_format(bytes),
            Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
        )
    }

    /// The image in `bytes` as a PNG of at most [`MAX_SIDE`] on its longer side. A PNG that is
    /// small enough is passed on as it is; an animation is cut to its first frame.
    pub(crate) fn from_file(bytes: &[u8]) -> Result<Self, ImageError> {
        let decoded = image::load_from_memory(bytes)?;
        let original = (decoded.width(), decoded.height());
        let is_small = original.0.max(original.1) <= MAX_SIDE;
        if is_small && image::guess_format(bytes)? == ImageFormat::Png {
            return Ok(Self {
                png: bytes.to_vec(),
                width: original.0,
                height: original.1,
                original,
            });
        }
        let scaled = if is_small {
            decoded
        } else {
            decoded.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle)
        };
        let mut png = Cursor::new(Vec::new());
        scaled.write_to(&mut png, ImageFormat::Png)?;
        Ok(Self {
            png: png.into_inner(),
            width: scaled.width(),
            height: scaled.height(),
            original,
        })
    }

    /// What the model is told alongside the image.
    pub(crate) fn caption(&self, path: &str) -> String {
        let (width, height) = self.original;
        if (width, height) == (self.width, self.height) {
            format!("{path}: image, {width}×{height}")
        } else {
            format!(
                "{path}: image, {width}×{height}, scaled down to {}×{}",
                self.width, self.height
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, RgbImage};

    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::new(width, height))
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn only_image_formats_that_can_be_decoded_are_readable() {
        assert!(Picture::is_readable(&encoded(2, 2, ImageFormat::Png)));
        assert!(Picture::is_readable(&encoded(2, 2, ImageFormat::Jpeg)));
        assert!(!Picture::is_readable(b"BM is not a bitmap here, just text"));
        assert!(!Picture::is_readable(b"fn main() {}"));
    }

    #[test]
    fn a_small_png_is_passed_on_untouched() {
        let bytes = encoded(40, 30, ImageFormat::Png);

        let picture = Picture::from_file(&bytes).unwrap();

        assert_eq!(picture.png, bytes);
        assert_eq!((picture.width, picture.height), (40, 30));
    }

    #[test]
    fn a_jpeg_becomes_a_png() {
        let picture = Picture::from_file(&encoded(40, 30, ImageFormat::Jpeg)).unwrap();

        assert_eq!(image::guess_format(&picture.png).unwrap(), ImageFormat::Png);
        assert_eq!((picture.width, picture.height), (40, 30));
    }

    #[test]
    fn a_large_image_is_scaled_down_keeping_its_shape() {
        let picture =
            Picture::from_file(&encoded(MAX_SIDE * 2, MAX_SIDE, ImageFormat::Png)).unwrap();

        assert_eq!((picture.width, picture.height), (MAX_SIDE, MAX_SIDE / 2));
        assert_eq!(picture.original, (MAX_SIDE * 2, MAX_SIDE));
        assert_eq!(
            picture.caption("a.png"),
            "a.png: image, 3136×1568, scaled down to 1568×784"
        );
    }
}
