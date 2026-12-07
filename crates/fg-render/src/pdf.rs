//! PDF export: the SVG export converted with svg2pdf (vector output; filters
//! such as shadows and blurs are rasterized by svg2pdf).

use fg_model::{Document, NodeId};

/// Exports a node (or a page) as a one-page PDF cropped to its bounds.
pub fn export_pdf(doc: &Document, id: NodeId) -> anyhow::Result<Vec<u8>> {
    let svg = crate::svg::export_svg(doc, id)?;
    svg_to_pdf(&svg.svg)
}

/// Converts SVG text to a PDF.
pub fn svg_to_pdf(svg: &str) -> anyhow::Result<Vec<u8>> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| anyhow::anyhow!("invalid SVG: {e}"))?;
    svg2pdf::to_pdf(&tree, svg2pdf::ConversionOptions::default(), svg2pdf::PageOptions::default()).map_err(|e| anyhow::anyhow!("PDF conversion failed: {e}"))
}
