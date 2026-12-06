//! CPU rasterizer (Vello CPU). No GPU required: this is the path for the
//! desktop canvas tiles, headless export (agents, CLI) and the web build.

use crate::{Camera, FrameStats};
use fg_model::{Color, Document, NodeId, NodeKind, Paint, StrokeAlign};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Ellipse, Rect, RoundedRect, Shape as _, Stroke};
use vello_cpu::peniko::Fill;
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

pub struct CpuRenderer {
    ctx: RenderContext,
    resources: Resources,
    pixmap: Pixmap,
}

fn to_color(c: Color, opacity: f32) -> AlphaColor<Srgb> {
    AlphaColor::new([c.r, c.g, c.b, c.a * opacity])
}

fn paint_color(p: &Paint) -> Option<AlphaColor<Srgb>> {
    match p {
        Paint::Solid { color, opacity, visible } => visible.then(|| to_color(*color, *opacity as f32)),
    }
}

/// Outline of a node in its local space.
fn node_path(kind: NodeKind, w: f64, h: f64, radius: f64) -> BezPath {
    let rect = Rect::new(0.0, 0.0, w, h);
    match kind {
        NodeKind::Ellipse => Ellipse::from_rect(rect).to_path(0.1),
        _ if radius > 0.0 => RoundedRect::from_rect(rect, radius.min(w.min(h) / 2.0)).to_path(0.1),
        _ => rect.to_path(0.1),
    }
}

impl CpuRenderer {
    /// `threads = 0` renders on the calling thread only.
    pub fn new(width: u16, height: u16, threads: u16) -> Self {
        let settings = RenderSettings { num_threads: threads, ..RenderSettings::default() };
        Self {
            ctx: RenderContext::new_with(width.max(1), height.max(1), settings),
            resources: Resources::new(),
            pixmap: Pixmap::new(width.max(1), height.max(1)),
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.pixmap.width(), self.pixmap.height())
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        let (width, height) = (width.max(1), height.max(1));
        if self.size() != (width, height) {
            self.ctx.reset_and_resize(width, height);
            self.pixmap = Pixmap::new(width, height);
        }
    }

    /// Renders the subtree at `root` (a page or any node) with `camera`
    /// mapping page coordinates to pixels. `background` fills the target first.
    pub fn render(
        &mut self,
        doc: &Document,
        root: NodeId,
        camera: &Camera,
        background: Option<Color>,
    ) -> FrameStats {
        let (w, h) = self.size();
        self.ctx.reset();
        let mut stats = FrameStats::default();
        if let Some(bg) = background {
            self.ctx.set_transform(Affine::IDENTITY);
            self.ctx.set_paint(to_color(bg, 1.0));
            self.ctx.fill_rect(&Rect::new(0.0, 0.0, w as f64, h as f64));
        }
        let view = Affine::translate((camera.pan_x, camera.pan_y)) * Affine::scale(camera.zoom);
        let viewport = Rect::new(0.0, 0.0, w as f64, h as f64);
        // Position the root in page space: its parent's page transform.
        let parent_t = doc
            .get(root)
            .and_then(|n| n.parent)
            .map_or(Affine::IDENTITY, |p| doc.page_transform(p));
        self.draw_node(doc, root, view * parent_t, viewport, &mut stats);
        self.ctx.flush();
        self.ctx.render(&mut self.pixmap, &mut self.resources);
        stats
    }

    fn draw_node(&mut self, doc: &Document, id: NodeId, parent_t: Affine, viewport: Rect, stats: &mut FrameStats) {
        let Some(n) = doc.get(id) else { return };
        let p = &n.props;
        if !p.visible {
            return;
        }
        if matches!(n.kind, NodeKind::Document | NodeKind::Page) {
            for &c in &n.children {
                self.draw_node(doc, c, parent_t, viewport, stats);
            }
            return;
        }

        let t = parent_t * n.local_transform();
        let (w, h) = (p.width, p.height);
        let stroke_pad = if p.strokes.is_empty() { 0.0 } else { p.stroke_weight };
        let bbox = t.transform_rect_bbox(Rect::new(-stroke_pad, -stroke_pad, w + stroke_pad, h + stroke_pad));
        let self_visible = bbox.intersect(viewport).area() > 0.0 || (bbox.width() == 0.0 || bbox.height() == 0.0) && viewport.contains(bbox.origin());
        let clips = n.kind == NodeKind::Frame && p.clips_content;
        if !self_visible && (clips || n.children.is_empty()) {
            stats.culled += 1;
            return;
        }
        stats.drawn += 1;

        let layered = p.opacity < 1.0;
        if layered {
            self.ctx.set_transform(Affine::IDENTITY);
            self.ctx.push_opacity_layer(p.opacity.clamp(0.0, 1.0) as f32);
        }

        let has_shape = !matches!(n.kind, NodeKind::Group | NodeKind::Text);
        let path = node_path(n.kind, w, h, p.corner_radius);
        if has_shape && self_visible {
            self.ctx.set_transform(t);
            for paint in &p.fills {
                if let Some(c) = paint_color(paint) {
                    self.ctx.set_paint(c);
                    self.ctx.fill_path(&path);
                }
            }
        }

        if !n.children.is_empty() {
            if clips {
                self.ctx.set_transform(t);
                self.ctx.push_clip_layer(&path);
            }
            for &c in &n.children {
                self.draw_node(doc, c, t, viewport, stats);
            }
            if clips {
                self.ctx.pop_layer();
            }
        }

        if n.kind == NodeKind::Text && self_visible && !p.characters.is_empty() {
            self.draw_text(p, t);
        }

        // Strokes go on top of fills and children.
        if has_shape && self_visible && !p.strokes.is_empty() && p.stroke_weight > 0.0 {
            self.draw_strokes(&path, t, w, h, p.stroke_weight, p.stroke_align, &p.strokes);
        }

        if layered {
            self.ctx.pop_layer();
        }
    }

    fn draw_text(&mut self, p: &fg_model::Props, t: Affine) {
        let layout = crate::text::layout(p);
        self.ctx.set_transform(t);
        for paint in &p.fills {
            let Some(color) = paint_color(paint) else { continue };
            self.ctx.set_paint(color);
            for line in layout.lines() {
                for item in line.items() {
                    let parley::PositionedLayoutItem::GlyphRun(run) = item else { continue };
                    let r = run.run();
                    let glyphs = run.positioned_glyphs().map(|g| vello_cpu::Glyph { id: g.id, x: g.x, y: g.y });
                    let coords: Vec<i16> = r.normalized_coords().iter().map(|c| c.to_bits()).collect();
                    self.ctx
                        .glyph_run(&mut self.resources, r.font())
                        .font_size(r.font_size())
                        .normalized_coords(&coords)
                        .hint(false)
                        .fill_glyphs(glyphs)
                        .ok();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strokes(&mut self, path: &BezPath, t: Affine, w: f64, h: f64, weight: f64, align: StrokeAlign, paints: &[Paint]) {
        self.ctx.set_transform(t);
        let width = match align {
            StrokeAlign::Center => weight,
            StrokeAlign::Inside | StrokeAlign::Outside => weight * 2.0,
        };
        match align {
            StrokeAlign::Center => {}
            StrokeAlign::Inside => self.ctx.push_clip_layer(path),
            StrokeAlign::Outside => {
                // Clip to everything *outside* the shape (even-odd with a big rect).
                let m = weight * 2.0 + 1.0;
                let mut outside = Rect::new(-m, -m, w + m, h + m).to_path(0.1);
                outside.extend(path.iter());
                self.ctx.set_fill_rule(Fill::EvenOdd);
                self.ctx.push_clip_layer(&outside);
                self.ctx.set_fill_rule(Fill::NonZero);
            }
        }
        self.ctx.set_stroke(Stroke::new(width));
        for paint in paints {
            if let Some(c) = paint_color(paint) {
                self.ctx.set_paint(c);
                self.ctx.stroke_path(path);
            }
        }
        if align != StrokeAlign::Center {
            self.ctx.pop_layer();
        }
    }

    /// Premultiplied RGBA8 pixels of the last frame.
    pub fn pixels(&self) -> &[u8] {
        self.pixmap.data_as_u8_slice()
    }

    pub fn to_png(&self) -> anyhow::Result<Vec<u8>> {
        Ok(self.pixmap.clone().into_png()?)
    }
}

/// Result of an export.
pub struct Export {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Renders a node (or a whole page) to PNG, cropped to its bounds.
/// The output is scaled down if it would exceed `max_dimension`.
pub fn export_png(
    doc: &Document,
    id: NodeId,
    scale: f64,
    max_dimension: u32,
    background: Option<Color>,
) -> anyhow::Result<Export> {
    let node = doc.node(id)?;
    let bounds = match node.kind {
        NodeKind::Page => node
            .children
            .iter()
            .filter_map(|c| doc.page_bounds(*c))
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0)),
        NodeKind::Document => anyhow::bail!("render a page or a node, not the document root"),
        _ => doc.page_bounds(id).expect("layer has bounds"),
    };
    let bounds = Rect::new(bounds.x0.floor(), bounds.y0.floor(), bounds.x1.ceil(), bounds.y1.ceil());
    let mut scale = scale.max(0.01);
    let longest = bounds.width().max(bounds.height()).max(1.0) * scale;
    if longest > max_dimension as f64 {
        scale *= max_dimension as f64 / longest;
    }
    let w = ((bounds.width() * scale).round() as u32).clamp(1, u16::MAX as u32);
    let h = ((bounds.height() * scale).round() as u32).clamp(1, u16::MAX as u32);
    let mut r = CpuRenderer::new(w as u16, h as u16, crate::default_threads());
    let camera = Camera { zoom: scale, pan_x: -bounds.x0 * scale, pan_y: -bounds.y0 * scale };
    r.render(doc, id, &camera, background);
    Ok(Export { png: r.to_png()?, width: w, height: h })
}
