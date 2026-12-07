//! Export of a node in any format (PNG, JPG, SVG, PDF).

use fg_model::{Color, Document, ExportFormat, NodeId};

/// An exported file.
pub struct ExportedFile {
    pub bytes: Vec<u8>,
    /// Pixel size for raster formats; size in design units for SVG and PDF.
    pub width: u32,
    pub height: u32,
}

/// Renders `id` like `cpu::export_png`, flattened onto `background` (white by
/// default, JPEG has no alpha) and encoded as JPEG.
pub fn export_jpg(doc: &Document, id: NodeId, scale: f64, max_dimension: u32, background: Option<Color>) -> anyhow::Result<crate::cpu::Export> {
    let bg = background.unwrap_or(Color::WHITE);
    let png = crate::cpu::export_png(doc, id, scale, max_dimension, Some(Color { a: 1.0, ..bg }))?;
    let img = image::load_from_memory_with_format(&png.png, image::ImageFormat::Png)?.to_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90).encode_image(&img)?;
    Ok(crate::cpu::Export { png: bytes, width: png.width, height: png.height })
}

/// Exports `id` as `format`. `scale` only matters for PNG and JPG. A page is
/// cropped to its content; PNG keeps transparency, JPG is flattened on white.
pub fn export_file(doc: &Document, id: NodeId, format: ExportFormat, scale: f64, max_dimension: u32, background: Option<Color>) -> anyhow::Result<ExportedFile> {
    Ok(match format {
        ExportFormat::Png => {
            let e = crate::cpu::export_png(doc, id, scale, max_dimension, background)?;
            ExportedFile { bytes: e.png, width: e.width, height: e.height }
        }
        ExportFormat::Jpg => {
            let e = export_jpg(doc, id, scale, max_dimension, background)?;
            ExportedFile { bytes: e.png, width: e.width, height: e.height }
        }
        ExportFormat::Svg => {
            let s = crate::svg::export_svg(doc, id)?;
            ExportedFile { bytes: s.svg.into_bytes(), width: s.width.round() as u32, height: s.height.round() as u32 }
        }
        ExportFormat::Pdf => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let s = crate::svg::export_bounds(doc, id)?;
                ExportedFile { bytes: crate::pdf::export_pdf(doc, id)?, width: s.width().round() as u32, height: s.height().round() as u32 }
            }
            #[cfg(target_arch = "wasm32")]
            anyhow::bail!("PDF export isn't available in the web build")
        }
    })
}
