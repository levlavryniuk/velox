//! Images as velox hands them to a model: PNG, at most [`MAX_SIDE`] on the longer side. `read`
//! and a pasted clipboard image go through the same rule, and a Thumbnail is scaled from the
//! result.

use std::io::Cursor;

use image::error::{ParameterError, ParameterErrorKind};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};

pub use image::ImageError;

/// The longest side of the image the model gets. Providers scale larger images down themselves,
/// so sending the pixels only costs bytes.
pub const MAX_SIDE: u32 = 1568;

/// An image, ready for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// The PNG bytes.
    pub png: Vec<u8>,
    /// The width of the PNG.
    pub width: u32,
    /// The height of the PNG.
    pub height: u32,
    /// The size of the image it was made from, which differs from the size above when it was
    /// scaled down.
    pub original: (u32, u32),
}

impl Picture {
    /// Whether `bytes` begin like an image of a kind that can be read.
    #[must_use]
    pub fn is_readable(bytes: &[u8]) -> bool {
        matches!(
            image::guess_format(bytes),
            Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
        )
    }

    /// The image in `bytes` as a PNG of at most [`MAX_SIDE`] on its longer side. A PNG that is
    /// small enough is passed on as it is; an animation is cut to its first frame.
    ///
    /// # Errors
    ///
    /// Returns [`ImageError`] when `bytes` do not decode as an image of a readable kind.
    pub fn from_file(bytes: &[u8]) -> Result<Self, ImageError> {
        let decoded = image::load_from_memory(bytes)?;
        let original = (decoded.width(), decoded.height());
        if original.0.max(original.1) <= MAX_SIDE && image::guess_format(bytes)? == ImageFormat::Png
        {
            return Ok(Self {
                png: bytes.to_vec(),
                width: original.0,
                height: original.1,
                original,
            });
        }
        Self::encoded(&decoded, MAX_SIDE, MAX_SIDE)
    }

    /// The `width` × `height` image whose pixels `rgba` holds, row by row and four bytes each,
    /// as a PNG of at most [`MAX_SIDE`] on its longer side.
    ///
    /// # Errors
    ///
    /// Returns [`ImageError`] when `rgba` is not `width` × `height` × 4 bytes long.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, ImageError> {
        let pixels = RgbaImage::from_raw(width, height, rgba).ok_or_else(|| {
            ImageError::Parameter(ParameterError::from_kind(
                ParameterErrorKind::DimensionMismatch,
            ))
        })?;
        Self::encoded(&DynamicImage::ImageRgba8(pixels), MAX_SIDE, MAX_SIDE)
    }

    /// The pixels, row by row and four bytes each.
    ///
    /// # Errors
    ///
    /// Returns [`ImageError`] when the PNG does not decode.
    pub fn rgba(&self) -> Result<Vec<u8>, ImageError> {
        let decoded = image::load_from_memory_with_format(&self.png, ImageFormat::Png)?;
        Ok(decoded.into_rgba8().into_raw())
    }

    /// The image scaled down to fit a `width` × `height` box, keeping its shape and the size of
    /// the image it was made from. One that fits already is returned as it is: an image is never
    /// scaled up.
    ///
    /// # Errors
    ///
    /// Returns [`ImageError`] when the PNG does not decode.
    pub fn fitted(&self, width: u32, height: u32) -> Result<Self, ImageError> {
        if self.width <= width && self.height <= height {
            return Ok(self.clone());
        }
        let decoded = image::load_from_memory_with_format(&self.png, ImageFormat::Png)?;
        Ok(Self {
            original: self.original,
            ..Self::encoded(&decoded, width, height)?
        })
    }

    /// `decoded` as a PNG, scaled down to fit a `width` × `height` box when it does not.
    fn encoded(decoded: &DynamicImage, width: u32, height: u32) -> Result<Self, ImageError> {
        let original = (decoded.width(), decoded.height());
        let fits = original.0 <= width && original.1 <= height;
        let resized;
        let image = if fits {
            decoded
        } else {
            resized = decoded.resize(width.max(1), height.max(1), FilterType::Triangle);
            &resized
        };
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png)?;
        Ok(Self {
            png: png.into_inner(),
            width: image.width(),
            height: image.height(),
            original,
        })
    }

    /// What the model is told alongside the image.
    #[must_use]
    pub fn caption(&self, path: &str) -> String {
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
    use image::RgbImage;

    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::new(width, height))
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    fn size_of(png: &[u8]) -> (u32, u32) {
        let decoded = image::load_from_memory_with_format(png, ImageFormat::Png).unwrap();
        (decoded.width(), decoded.height())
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
        assert_eq!(
            picture.fitted(100, 100).unwrap().original,
            (MAX_SIDE * 2, MAX_SIDE)
        );
    }

    #[test]
    fn clipboard_pixels_become_a_png_capped_like_a_file() {
        let (width, height) = (2000_usize, 1000_usize);
        let rgba = vec![255; width * height * 4];

        let picture = Picture::from_rgba(2000, 1000, rgba).unwrap();

        assert_eq!((picture.width, picture.height), (MAX_SIDE, 784));
        assert_eq!(size_of(&picture.png), (MAX_SIDE, 784));
        assert_eq!(picture.original, (2000, 1000));
    }

    #[test]
    fn small_clipboard_pixels_keep_their_size() {
        let picture = Picture::from_rgba(3, 2, vec![0; 3 * 2 * 4]).unwrap();

        assert_eq!(size_of(&picture.png), (3, 2));
        assert_eq!(picture.caption("pasted"), "pasted: image, 3×2");
    }

    #[test]
    fn pixels_that_do_not_match_the_size_are_refused() {
        assert!(Picture::from_rgba(3, 2, vec![0; 5]).is_err());
    }

    #[test]
    fn fitting_into_a_box_keeps_the_shape() {
        let picture = Picture::from_file(&encoded(400, 100, ImageFormat::Png)).unwrap();

        let wide = picture.fitted(200, 200).unwrap();
        let short = picture.fitted(400, 20).unwrap();

        assert_eq!((wide.width, wide.height), (200, 50));
        assert_eq!(size_of(&wide.png), (200, 50));
        assert_eq!((short.width, short.height), (80, 20));
    }

    #[test]
    fn an_image_that_fits_the_box_is_never_scaled_up() {
        let picture = Picture::from_file(&encoded(40, 30, ImageFormat::Png)).unwrap();

        assert_eq!(picture.fitted(400, 300).unwrap(), picture);
    }
}
