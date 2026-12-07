//! Scene rendering for Freegma.
//!
//! The canvas renderer is independent of the UI toolkit: it turns a
//! [`Document`] subtree plus a [`Camera`] into pixels. The same code path
//! serves the desktop canvas, headless export (agents, CLI) and, later, the
//! web build.

pub mod cpu;
pub mod boolean;
pub mod images;
pub mod text;
pub mod svg;
#[cfg(not(target_arch = "wasm32"))]
pub mod pdf;
pub mod export;
#[cfg(test)]
mod svg_tests;

use fg_model::Document;
pub use vello_cpu::peniko::Fill;

/// Winding number of `path` around a point (for hit-testing outlines).
pub fn kurbo_winding(path: &vello_cpu::kurbo::BezPath, (x, y): (f64, f64)) -> i32 {
    use vello_cpu::kurbo::Shape;
    path.winding(vello_cpu::kurbo::Point::new(x, y))
}

/// Maps page coordinates to pixels: `screen = page * zoom + pan`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self { pan_x: 0.0, pan_y: 0.0, zoom: 1.0 }
    }
}

impl Camera {
    /// Camera that fits `bounds` (page coordinates) inside a viewport.
    pub fn fit(bounds: kurbo::Rect, width: f64, height: f64, padding: f64, max_zoom: f64) -> Self {
        let avail_w = (width - 2.0 * padding).max(1.0);
        let avail_h = (height - 2.0 * padding).max(1.0);
        let zoom = (avail_w / bounds.width().max(1.0)).min(avail_h / bounds.height().max(1.0)).min(max_zoom);
        Self {
            zoom,
            pan_x: (width - bounds.width() * zoom) / 2.0 - bounds.x0 * zoom,
            pan_y: (height - bounds.height() * zoom) / 2.0 - bounds.y0 * zoom,
        }
    }

    pub fn screen_to_page(&self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.pan_x) / self.zoom, (y - self.pan_y) / self.zoom)
    }

    pub fn page_to_screen(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.zoom + self.pan_x, y * self.zoom + self.pan_y)
    }

    /// Zoom by `factor` keeping the screen point (`x`, `y`) fixed.
    pub fn zoom_at(&mut self, x: f64, y: f64, factor: f64) {
        let new_zoom = (self.zoom * factor).clamp(0.01, 256.0);
        let (cx, cy) = self.screen_to_page(x, y);
        self.zoom = new_zoom;
        self.pan_x = x - cx * new_zoom;
        self.pan_y = y - cy * new_zoom;
    }
}

/// Per-frame statistics.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub drawn: usize,
    pub culled: usize,
}

pub fn default_threads() -> u16 {
    std::thread::available_parallelism().map_or(0, |n| (n.get() as u16).saturating_sub(1).min(8))
}

/// Bounds of everything on a page, if anything.
pub fn page_content_bounds(doc: &Document, page: fg_model::NodeId) -> Option<kurbo::Rect> {
    doc.get(page)?.children.iter().filter_map(|c| doc.page_bounds(*c)).reduce(|a, b| a.union(b))
}

/// Page-space area a node paints for export: its box plus outer strokes and
/// shadows/blurs (like Figma's export bounds).
pub fn render_bounds(doc: &Document, id: fg_model::NodeId) -> Option<kurbo::Rect> {
    let n = doc.get(id)?;
    let b = doc.page_bounds(id)?;
    let p = &n.props;
    let stroke = match (p.strokes.iter().any(|s| s.is_visible()), p.stroke_align) {
        (false, _) => 0.0,
        (true, _) if n.kind == fg_model::NodeKind::Vector => p.stroke_weight,
        (true, fg_model::StrokeAlign::Inside) => 0.0,
        (true, fg_model::StrokeAlign::Center) => p.stroke_weight / 2.0,
        (true, fg_model::StrokeAlign::Outside) => p.stroke_weight,
    };
    let mut out = b.inflate(stroke, stroke);
    for e in &p.effects {
        match e {
            fg_model::Effect::DropShadow { offset, radius, spread, visible: true, .. } => {
                let grow = radius + spread;
                let shadow = b.inflate(grow, grow) + kurbo::Vec2::new(offset.x, offset.y);
                out = out.union(shadow);
            }
            fg_model::Effect::LayerBlur { radius, visible: true } => out = out.union(b.inflate(*radius, *radius)),
            _ => {}
        }
    }
    Some(out)
}

/// Page-space area a node paints (its box plus stroke and anti-aliasing
/// margins). Used to work out which canvas tiles an edit invalidates.
pub fn visual_bounds(doc: &Document, id: fg_model::NodeId) -> Option<kurbo::Rect> {
    let n = doc.get(id)?;
    let b = doc.page_bounds(id)?;
    let p = &n.props;
    let stroke = if p.strokes.is_empty() {
        0.0
    } else if n.kind == fg_model::NodeKind::Vector {
        p.stroke_weight * 2.0
    } else {
        match p.stroke_align {
            fg_model::StrokeAlign::Inside => 0.0,
            fg_model::StrokeAlign::Center => p.stroke_weight / 2.0,
            fg_model::StrokeAlign::Outside => p.stroke_weight,
        }
    };
    // Glyphs can overhang the text box (italics, fixed-size boxes).
    let text = if n.kind == fg_model::NodeKind::Text { p.font_size * 0.5 } else { 0.0 };
    let effects = p.effects.iter().map(fg_model::Effect::outset).fold(0.0, f64::max);
    let pad = stroke.max(effects) + text + 2.0;
    Some(b.inflate(pad, pad))
}
