//! Images used by image paints. Content-addressed by SHA-1 (like Figma's
//! `imageHash`), immutable, and shared by every snapshot of a document.

use std::sync::Arc;

/// Largest accepted image side, in pixels.
pub const MAX_IMAGE_SIDE: u32 = 16384;

/// An encoded image (PNG, JPEG, WebP or GIF) plus its pixel size.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageAsset {
    pub bytes: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
    /// File extension for the format ("png", "jpg", "webp", "gif").
    pub ext: &'static str,
}

impl ImageAsset {
    /// Checks the format and reads the size without decoding the pixels.
    pub fn new(bytes: Vec<u8>) -> Result<(String, ImageAsset), String> {
        let ext = match imagesize::image_type(&bytes).map_err(|_| "not an image (expected PNG, JPEG, WebP or GIF)".to_string())? {
            imagesize::ImageType::Png => "png",
            imagesize::ImageType::Jpeg => "jpg",
            imagesize::ImageType::Webp => "webp",
            imagesize::ImageType::Gif => "gif",
            other => return Err(format!("unsupported image format {other:?} (use PNG, JPEG, WebP or GIF)")),
        };
        let size = imagesize::blob_size(&bytes).map_err(|e| format!("can't read image size: {e}"))?;
        let (width, height) = (size.width as u32, size.height as u32);
        if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
            return Err(format!("image is {width}x{height}; sides must be 1..={MAX_IMAGE_SIDE} px"));
        }
        let hash = sha1_smol::Sha1::from(&bytes).digest().to_string();
        Ok((hash, ImageAsset { bytes: bytes.into(), width, height, ext }))
    }
}

/// 2x1 PNG (a red and a blue pixel), for tests.
#[doc(hidden)]
pub fn sample_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
        0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x7b, 0x40, 0xe8, 0xdd, 0x00, 0x00, 0x00, 0x0f, 0x49,
        0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xc0, 0xc0, 0xf0, 0x1f, 0x00, 0x07, 0x00, 0x01, 0xff, 0x7e,
        0x08, 0xb1, 0xd0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

