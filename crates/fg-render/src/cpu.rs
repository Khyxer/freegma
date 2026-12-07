//! CPU rasterizer (Vello CPU). No GPU required: this is the path for the
//! desktop canvas tiles, headless export (agents, CLI) and the web build.

use crate::{Camera, FrameStats};
use fg_model::{Color, Document, Effect, NodeId, NodeKind, Paint, Props, StrokeAlign};
use vello_cpu::color::{AlphaColor, DynamicColor, Srgb};
use vello_cpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_cpu::kurbo::{Affine, BezPath, Ellipse, Point, Rect, RoundedRect, Shape as _, Stroke, Vec2};
use vello_cpu::peniko::{self, BlendMode, Compose, Fill, Mix};
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

pub struct CpuRenderer {
    ctx: RenderContext,
    /// Single-threaded context for scenes with filters (shadows, blurs), which
    /// Vello CPU can't render multi-threaded. Created on demand.
    filter_ctx: Option<RenderContext>,
    threads: u16,
    resources: Resources,
    pixmap: Pixmap,
}

fn to_color(c: Color, opacity: f32) -> AlphaColor<Srgb> {
    AlphaColor::new([c.r, c.g, c.b, c.a * opacity])
}

/// Figma's `[[a, c, e], [b, d, f]]` as a kurbo affine.
fn figma_affine(t: &fg_model::Transform) -> Affine {
    Affine::new([t[0][0], t[1][0], t[0][1], t[1][1], t[0][2], t[1][2]])
}

/// Blur standard deviation for a Figma blur radius (CSS convention: radius = 2σ).
fn sigma(radius: f64) -> f32 {
    (radius.max(0.0) / 2.0) as f32
}

/// Uniform scale of a transform (page units to pixels).
fn scale_of(t: Affine) -> f64 {
    t.determinant().abs().sqrt()
}

fn blend_mode(mode: fg_model::BlendMode) -> Option<BlendMode> {
    use fg_model::BlendMode as B;
    let mix = match mode {
        B::PassThrough | B::Normal => return None,
        B::LinearDodge => return Some(BlendMode::new(Mix::Normal, Compose::Plus)),
        B::Darken => Mix::Darken,
        B::Multiply | B::LinearBurn => Mix::Multiply,
        B::ColorBurn => Mix::ColorBurn,
        B::Lighten => Mix::Lighten,
        B::Screen => Mix::Screen,
        B::ColorDodge => Mix::ColorDodge,
        B::Overlay => Mix::Overlay,
        B::SoftLight => Mix::SoftLight,
        B::HardLight => Mix::HardLight,
        B::Difference => Mix::Difference,
        B::Exclusion => Mix::Exclusion,
        B::Hue => Mix::Hue,
        B::Saturation => Mix::Saturation,
        B::Color => Mix::Color,
        B::Luminosity => Mix::Luminosity,
    };
    Some(BlendMode::new(mix, Compose::SrcOver))
}

/// Outline of a node in its local space, grown by `spread` (negative shrinks).
fn node_path(kind: NodeKind, w: f64, h: f64, radii: [f64; 4], spread: f64) -> BezPath {
    let rect = Rect::new(-spread, -spread, w + spread, h + spread);
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return BezPath::new();
    }
    match kind {
        NodeKind::Ellipse => Ellipse::from_rect(rect).to_path(0.1),
        _ if radii.iter().any(|r| *r > 0.0) => {
            let max = rect.width().min(rect.height()) / 2.0;
            let r = radii.map(|r| if r > 0.0 { (r + spread).clamp(0.0, max) } else { 0.0 });
            RoundedRect::from_rect(rect, kurbo::RoundedRectRadii::new(r[0], r[1], r[2], r[3])).to_path(0.1)
        }
        _ => rect.to_path(0.1),
    }
}

/// Outline of a node in its local space and the fill rule to use with it.
/// Shapes can be grown by `spread` (negative shrinks); vectors ignore it.
pub fn outline(doc: &Document, n: &fg_model::Node, spread: f64) -> (BezPath, Fill) {
    let p = &n.props;
    match n.kind {
        NodeKind::BooleanOperation => ((*crate::boolean::boolean_path(doc, n)).clone(), Fill::EvenOdd),
        NodeKind::Vector => {
            let mut out = BezPath::new();
            for vp in &p.vector_paths {
                if let Ok(path) = vp.parse() {
                    out.extend(path.iter());
                }
            }
            let rule = match p.vector_paths.first().map(|v| v.winding_rule) {
                Some(fg_model::WindingRule::Evenodd) => Fill::EvenOdd,
                _ => Fill::NonZero,
            };
            (out, rule)
        }
        _ => (node_path(n.kind, p.width, p.height, p.corner_radii(), spread), Fill::NonZero),
    }
}

/// The stroke style of a node (width given separately for inside/outside alignment).
fn stroke_style(p: &Props, width: f64) -> Stroke {
    use fg_model::{StrokeCap, StrokeJoin};
    use vello_cpu::kurbo::{Cap, Join};
    let cap = match p.stroke_cap {
        StrokeCap::None => Cap::Butt,
        StrokeCap::Round => Cap::Round,
        StrokeCap::Square => Cap::Square,
    };
    let join = match p.stroke_join {
        StrokeJoin::Miter => Join::Miter,
        StrokeJoin::Bevel => Join::Bevel,
        StrokeJoin::Round => Join::Round,
    };
    let mut stroke = Stroke::new(width).with_caps(cap).with_join(join);
    let dashes: Vec<f64> = p.dash_pattern.iter().copied().filter(|d| d.is_finite() && *d >= 0.0).collect();
    if dashes.iter().sum::<f64>() > 0.0 {
        stroke = stroke.with_dashes(0.0, dashes);
    }
    stroke
}

/// Whether drawing `id` needs filter layers.
pub fn subtree_has_filters(doc: &Document, id: NodeId) -> bool {
    let Some(n) = doc.get(id) else { return false };
    n.props.visible
        && (n.props.effects.iter().any(|e| e.is_visible() && !matches!(e, Effect::BackgroundBlur { .. }))
            || n.children.iter().any(|&c| subtree_has_filters(doc, c)))
}

/// Geometry a paint is applied to.
enum Shape<'a> {
    Fill(&'a BezPath),
    Stroke(&'a BezPath),
}

impl CpuRenderer {
    /// `threads = 0` renders on the calling thread only.
    pub fn new(width: u16, height: u16, threads: u16) -> Self {
        let settings = RenderSettings { num_threads: threads, ..RenderSettings::default() };
        Self {
            ctx: RenderContext::new_with(width.max(1), height.max(1), settings),
            filter_ctx: None,
            threads,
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
            self.filter_ctx = None;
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
        // Filters panic in multi-threaded contexts: swap in a single-threaded one.
        let use_filter_ctx = self.threads > 0 && subtree_has_filters(doc, root);
        if use_filter_ctx {
            let single = RenderSettings { num_threads: 0, ..RenderSettings::default() };
            let ctx = self.filter_ctx.take().unwrap_or_else(|| RenderContext::new_with(w, h, single));
            self.filter_ctx = Some(std::mem::replace(&mut self.ctx, ctx));
        }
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
        if use_filter_ctx {
            let threaded = self.filter_ctx.take().expect("swapped above");
            self.filter_ctx = Some(std::mem::replace(&mut self.ctx, threaded));
        }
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
        // Miter joins and caps on vectors can reach further than the stroke width.
        let stroke_pad = if p.strokes.is_empty() { 0.0 } else if n.kind == NodeKind::Vector { p.stroke_weight * 2.0 } else { p.stroke_weight };
        let effect_pad = p.effects.iter().map(Effect::outset).fold(0.0, f64::max);
        let local_box = Rect::new(-stroke_pad, -stroke_pad, w + stroke_pad, h + stroke_pad);
        let bbox = t.transform_rect_bbox(local_box).inflate(effect_pad * scale_of(t), effect_pad * scale_of(t));
        let self_visible = bbox.intersect(viewport).area() > 0.0 || (bbox.width() == 0.0 || bbox.height() == 0.0) && viewport.contains(bbox.origin());
        let clips = n.kind.is_frame_like() && p.clips_content;
        if !self_visible && (clips || n.children.is_empty()) {
            stats.culled += 1;
            return;
        }
        stats.drawn += 1;

        let blend = blend_mode(p.blend_mode);
        let layered = p.opacity < 1.0 || blend.is_some();
        if layered {
            self.ctx.set_transform(Affine::IDENTITY);
            self.ctx.push_layer(None, blend, Some(p.opacity.clamp(0.0, 1.0) as f32), None, None);
        }

        let s = scale_of(t);
        let has_shape = !matches!(n.kind, NodeKind::Group | NodeKind::Text);
        for e in &p.effects {
            if let Effect::DropShadow { color, offset, radius, spread, visible: true } = e {
                let (dx, dy) = (offset.x, offset.y);
                if *spread != 0.0 && has_shape && n.kind != NodeKind::Vector {
                    // Shape-based shadow: the grown outline, offset and blurred.
                    let path = node_path(n.kind, w, h, p.corner_radii(), *spread);
                    self.ctx.set_transform(Affine::scale(s));
                    self.ctx.push_filter_layer(blur_filter(*radius));
                    self.ctx.set_transform(Affine::translate((dx * s, dy * s)) * t);
                    self.ctx.set_paint(to_color(*color, 1.0));
                    self.ctx.fill_path(&path);
                    self.ctx.pop_layer();
                } else {
                    // Content-based shadow: the layer's alpha, offset and blurred.
                    self.ctx.set_transform(Affine::scale(s));
                    self.ctx.push_filter_layer(Filter::from_primitive(FilterPrimitive::DropShadowOnly {
                        dx: dx as f32,
                        dy: dy as f32,
                        std_deviation: sigma(*radius),
                        color: to_color(*color, 1.0),
                        edge_mode: EdgeMode::None,
                    }));
                    self.draw_content(doc, n, t, self_visible, clips, viewport, &mut FrameStats::default());
                    self.ctx.pop_layer();
                }
            }
        }

        let blur = p.effects.iter().find_map(|e| match e {
            Effect::LayerBlur { radius, visible: true } if *radius > 0.0 => Some(*radius),
            _ => None,
        });
        if let Some(radius) = blur {
            self.ctx.set_transform(Affine::scale(s));
            self.ctx.push_filter_layer(blur_filter(radius));
        }
        self.draw_content(doc, n, t, self_visible, clips, viewport, stats);
        if blur.is_some() {
            self.ctx.pop_layer();
        }

        if layered {
            self.ctx.pop_layer();
        }
    }

    /// Fills, inner shadows, children, text and strokes of a node.
    #[allow(clippy::too_many_arguments)]
    fn draw_content(&mut self, doc: &Document, n: &fg_model::Node, t: Affine, self_visible: bool, clips: bool, viewport: Rect, stats: &mut FrameStats) {
        let p = &n.props;
        let (w, h) = (p.width, p.height);
        let has_shape = !matches!(n.kind, NodeKind::Group | NodeKind::Text);
        let (path, rule) = outline(doc, n, 0.0);
        if has_shape && self_visible {
            self.ctx.set_fill_rule(rule);
            for paint in &p.fills {
                self.draw_paint(doc, paint, t, w, h, Shape::Fill(&path));
            }
            self.ctx.set_fill_rule(Fill::NonZero);
            for e in &p.effects {
                if let Effect::InnerShadow { color, offset, radius, spread, visible: true } = e {
                    self.draw_inner_shadow(doc, n, t, &path, rule, *color, (offset.x, offset.y), *radius, *spread);
                }
            }
        }

        // A boolean's children only provide its shape.
        if !n.children.is_empty() && n.kind != NodeKind::BooleanOperation {
            if clips {
                self.ctx.set_transform(t);
                self.ctx.set_fill_rule(rule);
                self.ctx.push_clip_layer(&path);
                self.ctx.set_fill_rule(Fill::NonZero);
            }
            // A mask clips the siblings above it (to the end of the parent) and isn't drawn.
            let mut masks = 0;
            for &c in &n.children {
                if let Some(cn) = doc.get(c)
                    && cn.props.is_mask
                    && cn.props.visible
                {
                    let (mask, mask_rule) = outline(doc, cn, 0.0);
                    self.ctx.set_transform(t * cn.local_transform());
                    self.ctx.set_fill_rule(mask_rule);
                    self.ctx.push_clip_layer(&mask);
                    self.ctx.set_fill_rule(Fill::NonZero);
                    masks += 1;
                    continue;
                }
                self.draw_node(doc, c, t, viewport, stats);
            }
            for _ in 0..masks {
                self.ctx.pop_layer();
            }
            if clips {
                self.ctx.pop_layer();
            }
        }

        if n.kind == NodeKind::Text && self_visible && !p.characters.is_empty() {
            self.draw_text(doc, p, t);
        }

        // Strokes go on top of fills and children.
        if has_shape && self_visible && !p.strokes.is_empty() && p.stroke_weight > 0.0 {
            // Open paths can only be stroked centered.
            let align = if n.kind == NodeKind::Vector && fg_model::has_open_subpath(&path) { StrokeAlign::Center } else { p.stroke_align };
            self.draw_strokes(doc, p, &path, rule, t, align);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner_shadow(&mut self, doc: &Document, n: &fg_model::Node, t: Affine, path: &BezPath, rule: Fill, color: Color, (dx, dy): (f64, f64), radius: f64, spread: f64) {
        let s = scale_of(t);
        let (w, h) = (n.props.width, n.props.height);
        // Everything outside the (offset, shrunk) shape casts the shadow inward.
        let m = radius * 3.0 + dx.abs() + dy.abs() + spread.abs() + 1.0;
        let mut source = Rect::new(-m, -m, w + m, h + m).to_path(0.1);
        source.extend(outline(doc, n, -spread).0.iter());
        self.ctx.set_transform(t);
        self.ctx.set_fill_rule(rule);
        self.ctx.push_clip_layer(path);
        self.ctx.set_fill_rule(Fill::NonZero);
        self.ctx.set_transform(Affine::scale(s));
        self.ctx.push_filter_layer(blur_filter(radius));
        self.ctx.set_transform(Affine::translate((dx * s, dy * s)) * t);
        self.ctx.set_paint(to_color(color, 1.0));
        self.ctx.set_fill_rule(Fill::EvenOdd);
        self.ctx.fill_path(&source);
        self.ctx.set_fill_rule(Fill::NonZero);
        self.ctx.pop_layer();
        self.ctx.pop_layer();
    }

    /// Draws `shape` (in the node's local space, transform `t`) with `paint`.
    fn draw_paint(&mut self, doc: &Document, paint: &Paint, t: Affine, w: f64, h: f64, shape: Shape) {
        if !paint.is_visible() {
            return;
        }
        self.ctx.set_transform(t);
        let draw = |ctx: &mut RenderContext| match shape {
            Shape::Fill(path) => ctx.fill_path(path),
            Shape::Stroke(path) => ctx.stroke_path(path),
        };
        let g = match paint {
            Paint::Solid { color, opacity, .. } => {
                self.ctx.set_paint(to_color(*color, *opacity as f32));
                draw(&mut self.ctx);
                return;
            }
            Paint::Image(img) => {
                self.draw_image(doc, img, t, w, h, draw);
                return;
            }
            _ => paint.gradient().expect("gradient paint"),
        };
        let mut stops: Vec<_> = g.gradient_stops.iter().filter(|s| s.position.is_finite()).copied().collect();
        stops.sort_by(|a, b| a.position.total_cmp(&b.position));
        let opacity = g.opacity.clamp(0.0, 1.0) as f32;
        match stops.as_slice() {
            [] => return,
            [only] => {
                self.ctx.set_paint(to_color(only.color, opacity));
                draw(&mut self.ctx);
                return;
            }
            _ => {}
        }
        // Gradient space -> normalized box -> local space.
        let to_local = Affine::scale_non_uniform(w, h) * figma_affine(&g.gradient_transform).inverse();
        if !to_local.determinant().is_normal() {
            return;
        }
        let peniko_stops: Vec<peniko::ColorStop> = stops
            .iter()
            .map(|s| (s.position.clamp(0.0, 1.0) as f32, DynamicColor::from_alpha_color(to_color(s.color, opacity))).into())
            .collect();
        let gradient = |g: peniko::Gradient| g.with_stops(peniko_stops.as_slice());
        self.ctx.set_paint_transform(to_local);
        match paint {
            Paint::GradientLinear(_) => {
                self.ctx.set_paint(gradient(peniko::Gradient::new_linear((0.0, 0.5), (1.0, 0.5))));
                draw(&mut self.ctx);
            }
            Paint::GradientRadial(_) => {
                self.ctx.set_paint(gradient(peniko::Gradient::new_radial((0.5, 0.5), 0.5)));
                draw(&mut self.ctx);
            }
            Paint::GradientAngular(_) => {
                self.ctx.set_paint(gradient(peniko::Gradient::new_sweep((0.5, 0.5), 0.0, std::f32::consts::TAU)));
                draw(&mut self.ctx);
            }
            Paint::GradientDiamond(_) => {
                // |dx| + |dy| is linear inside each quadrant: one linear gradient per
                // quadrant, clipped without anti-aliasing so the seams don't show.
                let c = Point::new(0.5, 0.5);
                let big = 1.0e4;
                for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
                    let corner = c + Vec2::new(sx * big, sy * big);
                    let mut quad = BezPath::new();
                    quad.move_to(to_local * c);
                    quad.line_to(to_local * Point::new(corner.x, c.y));
                    quad.line_to(to_local * corner);
                    quad.line_to(to_local * Point::new(c.x, corner.y));
                    quad.close_path();
                    self.ctx.reset_paint_transform();
                    self.ctx.set_aliasing_threshold(Some(128));
                    self.ctx.push_clip_layer(&quad);
                    self.ctx.set_aliasing_threshold(None);
                    self.ctx.set_paint_transform(to_local);
                    self.ctx.set_paint(gradient(peniko::Gradient::new_linear(c, c + Vec2::new(sx * 0.25, sy * 0.25))));
                    draw(&mut self.ctx);
                    self.ctx.pop_layer();
                }
            }
            Paint::Solid { .. } | Paint::Image(_) => unreachable!(),
        }
        self.ctx.reset_paint_transform();
    }

    /// Image paint: maps image pixels into the layer per scale mode, picks a
    /// mip level for the on-screen size and clips where the image doesn't extend.
    fn draw_image(&mut self, doc: &Document, img: &fg_model::ImagePaint, t: Affine, w: f64, h: f64, draw: impl Fn(&mut RenderContext)) {
        use fg_model::ScaleMode;
        use vello_cpu::peniko::{Extend, ImageQuality, ImageSampler};
        let decoded = doc.image(&img.image_hash).and_then(|a| crate::images::decoded(&img.image_hash, a));
        let Some(decoded) = decoded else {
            // Missing or undecodable image: neutral placeholder.
            self.ctx.set_paint(to_color(Color::from_hex_u32(0xE5E5E5), img.opacity as f32));
            draw(&mut self.ctx);
            return;
        };
        let full = &decoded.levels[0];
        let (iw, ih) = (full.width() as f64, full.height() as f64);
        let centered = |s: f64| Affine::translate(((w - iw * s) / 2.0, (h - ih * s) / 2.0)) * Affine::scale(s);
        let (to_local, clip, repeat) = match img.scale_mode {
            ScaleMode::Fill => (centered((w / iw).max(h / ih)), false, false),
            ScaleMode::Fit => (centered((w / iw).min(h / ih)), true, false),
            ScaleMode::Crop => {
                let m = figma_affine(&img.image_transform);
                if !m.determinant().is_normal() {
                    return;
                }
                (Affine::scale_non_uniform(w, h) * m.inverse() * Affine::scale_non_uniform(1.0 / iw, 1.0 / ih), true, false)
            }
            ScaleMode::Tile => (Affine::scale(img.scaling_factor.max(0.01)), false, true),
        };
        if !to_local.determinant().is_normal() {
            return;
        }
        let (pixmap, factor) = decoded.level_for(scale_of(t * to_local));
        let extend = if repeat { Extend::Repeat } else { Extend::Pad };
        let quality = if scale_of(t * to_local) * factor > 1.5 { ImageQuality::High } else { ImageQuality::Medium };
        let brush = vello_cpu::Image {
            image: vello_cpu::ImageSource::Pixmap(pixmap),
            sampler: ImageSampler { x_extend: extend, y_extend: extend, quality, alpha: img.opacity.clamp(0.0, 1.0) as f32 },
        };
        if clip {
            self.ctx.push_clip_layer(&(to_local * Rect::new(0.0, 0.0, iw, ih).to_path(0.1)));
        }
        self.ctx.set_paint_transform(to_local * Affine::scale(factor));
        self.ctx.set_paint(brush);
        draw(&mut self.ctx);
        self.ctx.reset_paint_transform();
        if clip {
            self.ctx.pop_layer();
        }
    }

    fn draw_text(&mut self, doc: &Document, p: &fg_model::Props, t: Affine) {
        let layout = crate::text::layout(p);
        let shifts = crate::text::LineShifts::of(p, &layout);
        // Brush 0 = the layer's fills; brush i + 1 = fills of style range i.
        let groups = std::iter::once((0u32, &p.fills))
            .chain(p.text_style_ranges.iter().enumerate().filter_map(|(i, r)| r.style.fills.as_ref().map(|f| (i as u32 + 1, f))));
        for (brush, fills) in groups {
            for paint in fills.iter().filter(|p| p.is_visible()) {
                if let Paint::Solid { color, opacity, .. } = paint {
                    self.ctx.set_paint(to_color(*color, *opacity as f32));
                    self.fill_glyphs(&layout, &shifts, t, brush);
                    continue;
                }
                // Gradient: paint the text box, keeping only what falls inside the glyphs.
                self.ctx.set_transform(Affine::IDENTITY);
                self.ctx.push_layer(None, None, None, None, None);
                self.ctx.set_paint(AlphaColor::<Srgb>::BLACK);
                self.fill_glyphs(&layout, &shifts, t, brush);
                self.ctx.set_transform(Affine::IDENTITY);
                self.ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, Compose::SrcIn)), None, None, None);
                let pad = p.font_size;
                let area = Rect::new(-pad, -pad, p.width + pad, p.height + pad).to_path(0.1);
                self.draw_paint(doc, paint, t, p.width, p.height, Shape::Fill(&area));
                self.ctx.pop_layer();
                self.ctx.pop_layer();
            }
        }
    }

    /// Draws the glyphs (and underlines/strikethroughs) of `layout` that use
    /// `brush`, with the current paint.
    fn fill_glyphs(&mut self, layout: &crate::text::TextLayout, shifts: &crate::text::LineShifts, t: Affine, brush: u32) {
        for (i, line) in layout.lines().enumerate() {
            self.ctx.set_transform(t * Affine::translate((0.0, shifts.line(i) as f64)));
            for item in line.items() {
                let parley::PositionedLayoutItem::GlyphRun(run) = item else { continue };
                let style = run.style();
                if style.brush != brush {
                    continue;
                }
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
                let m = r.font_metrics();
                for (deco, offset, size) in [
                    (&style.underline, m.underline_offset, m.underline_size),
                    (&style.strikethrough, m.strikethrough_offset, m.strikethrough_size),
                ] {
                    if let Some(d) = deco {
                        let offset = d.offset.unwrap_or(offset) as f64;
                        let size = (d.size.unwrap_or(size) as f64).max(1.0 / 16.0);
                        let y = run.baseline() as f64 - offset;
                        let x = run.offset() as f64;
                        self.ctx.fill_rect(&Rect::new(x, y, x + run.advance() as f64, y + size));
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strokes(&mut self, doc: &Document, p: &Props, path: &BezPath, rule: Fill, t: Affine, align: StrokeAlign) {
        let (w, h, weight) = (p.width, p.height, p.stroke_weight);
        self.ctx.set_transform(t);
        let width = match align {
            StrokeAlign::Center => weight,
            StrokeAlign::Inside | StrokeAlign::Outside => weight * 2.0,
        };
        match align {
            StrokeAlign::Center => {}
            StrokeAlign::Inside => {
                self.ctx.set_fill_rule(rule);
                self.ctx.push_clip_layer(path);
                self.ctx.set_fill_rule(Fill::NonZero);
            }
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
        self.ctx.set_stroke(stroke_style(p, width));
        for paint in &p.strokes {
            self.draw_paint(doc, paint, t, w, h, Shape::Stroke(path));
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
fn blur_filter(radius: f64) -> Filter {
    let sd = sigma(radius);
    Filter::from_primitive(FilterPrimitive::GaussianBlur { std_deviation_x: sd, std_deviation_y: sd, edge_mode: EdgeMode::None })
}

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
            .filter_map(|c| crate::render_bounds(doc, *c))
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0)),
        NodeKind::Document => anyhow::bail!("render a page or a node, not the document root"),
        _ => crate::render_bounds(doc, id).expect("layer has bounds"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use fg_model::{Op, PropsPatch};

    /// A page with one 100x100 rectangle at (50, 50) using `patch`.
    fn scene(patch: PropsPatch) -> (Document, NodeId) {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let id = doc.alloc_id();
        let mut props = NodeKind::Rectangle.default_props();
        props.apply(&PropsPatch { x: Some(50.0), y: Some(50.0), ..patch });
        doc.apply(&Op::Insert { id, kind: NodeKind::Rectangle, parent: page, index: 0, props: Box::new(props) }).unwrap();
        (doc, page)
    }

    fn render(doc: &Document, page: NodeId, threads: u16) -> CpuRenderer {
        let mut r = CpuRenderer::new(200, 200, threads);
        r.render(doc, page, &Camera::default(), Some(Color::WHITE));
        r
    }

    fn pixel(r: &CpuRenderer, x: usize, y: usize) -> [u8; 4] {
        let i = (y * 200 + x) * 4;
        r.pixels()[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn linear_gradient_and_rotation() {
        let stops = r##"[{"position":0,"color":"#FF0000"},{"position":1,"color":"#0000FF"}]"##;
        let paint = |t: &str| serde_json::from_str::<Paint>(&format!(r#"{{"type":"GRADIENT_LINEAR","gradient_stops":{stops}{t}}}"#)).unwrap();
        let (doc, page) = scene(PropsPatch { fills: Some(vec![paint("")]), ..Default::default() });
        let r = render(&doc, page, 0);
        let (left, right) = (pixel(&r, 52, 100), pixel(&r, 147, 100));
        assert!(left[0] > 230 && left[2] < 25, "left is red: {left:?}");
        assert!(right[2] > 230 && right[0] < 25, "right is blue: {right:?}");
        // Top to bottom.
        let (doc, page) = scene(PropsPatch { fills: Some(vec![paint(r#","gradient_transform":[[0,1,0],[-1,0,1]]"#)]), ..Default::default() });
        let r = render(&doc, page, 0);
        let (top, bottom) = (pixel(&r, 100, 52), pixel(&r, 100, 147));
        assert!(top[0] > 230 && bottom[2] > 230, "top {top:?} bottom {bottom:?}");
    }

    #[test]
    fn drop_shadow_and_layer_blur() {
        let fills = Some(vec![Paint::solid(Color::BLACK)]);
        let effects: Vec<Effect> = serde_json::from_str(r##"[{"type":"DROP_SHADOW","color":"#FF0000","offset":{"x":0,"y":20},"radius":0}]"##).unwrap();
        let (doc, page) = scene(PropsPatch { fills: fills.clone(), effects: Some(effects), ..Default::default() });
        // Multi-threaded renderers fall back to a single-threaded context for filters.
        let r = render(&doc, page, 2);
        assert_eq!(pixel(&r, 100, 160), [255, 0, 0, 255], "shadow below the shape");
        assert_eq!(pixel(&r, 100, 100), [0, 0, 0, 255], "shape on top of its shadow");
        assert_eq!(pixel(&r, 100, 40), [255, 255, 255, 255], "nothing above");

        let effects: Vec<Effect> = serde_json::from_str(r#"[{"type":"LAYER_BLUR","radius":20}]"#).unwrap();
        let (doc, page) = scene(PropsPatch { fills, effects: Some(effects), ..Default::default() });
        let r = render(&doc, page, 0);
        let edge = pixel(&r, 50, 100);
        assert!(edge[0] > 60 && edge[0] < 200, "blurred edge is gray: {edge:?}");
    }

    #[test]
    fn image_scale_modes() {
        let image = |doc: &mut Document, mode: &str, extra: &str| {
            let hash = doc.add_image(fg_model::sample_png()).unwrap();
            let paint: Paint = serde_json::from_str(&format!(r#"{{"type":"IMAGE","image_hash":"{hash}","scale_mode":"{mode}"{extra}}}"#)).unwrap();
            let id = doc.get(doc.pages()[0]).unwrap().children[0];
            doc.apply(&Op::Set { id, patch: Box::new(PropsPatch { fills: Some(vec![paint]), ..Default::default() }) }).unwrap();
        };
        // Bilinear filtering blends near the red/blue boundary: check the dominant color.
        let red = |p: [u8; 4]| p[0] > 200 && p[2] < 60;
        let blue = |p: [u8; 4]| p[2] > 200 && p[0] < 60;
        let (mut doc, page) = scene(PropsPatch::default());
        // FILL covers the 100x100 box: the 2x1 image becomes 200x100, centered.
        image(&mut doc, "FILL", "");
        let r = render(&doc, page, 0);
        assert!(red(pixel(&r, 52, 100)), "{:?}", pixel(&r, 52, 100));
        assert!(blue(pixel(&r, 148, 100)), "{:?}", pixel(&r, 148, 100));
        // FIT: 100x50, centered vertically; above and below stays empty.
        image(&mut doc, "FIT", "");
        let r = render(&doc, page, 0);
        assert_eq!(pixel(&r, 60, 60), [255, 255, 255, 255], "clipped outside the image");
        assert!(red(pixel(&r, 52, 100)), "{:?}", pixel(&r, 52, 100));
        // TILE at 10x: 20x10 tiles, so red/blue alternate every 10 px.
        image(&mut doc, "TILE", r#","scaling_factor":10"#);
        let r = render(&doc, page, 0);
        assert!(red(pixel(&r, 55, 55)), "{:?}", pixel(&r, 55, 55));
        assert!(blue(pixel(&r, 65, 55)), "{:?}", pixel(&r, 65, 55));
        assert!(red(pixel(&r, 75, 95)), "{:?}", pixel(&r, 75, 95));
        // A paint whose image is missing draws a placeholder instead of failing.
        let missing: Paint = serde_json::from_str(r#"{"type":"IMAGE","image_hash":"nope"}"#).unwrap();
        let (doc, page) = scene(PropsPatch { fills: Some(vec![missing]), ..Default::default() });
        assert_eq!(pixel(&render(&doc, page, 0), 100, 100), [229, 229, 229, 255]);
    }

    #[test]
    fn multiply_blend() {
        let mut doc = scene(PropsPatch { fills: Some(vec![Paint::solid("#00FFFF".parse().unwrap())]), ..Default::default() }).0;
        let page = doc.pages()[0];
        let id = doc.alloc_id();
        let mut props = NodeKind::Rectangle.default_props();
        props.apply(&PropsPatch {
            x: Some(100.0),
            y: Some(50.0),
            fills: Some(vec![Paint::solid("#FFFF00".parse().unwrap())]),
            blend_mode: Some(fg_model::BlendMode::Multiply),
            ..Default::default()
        });
        doc.apply(&Op::Insert { id, kind: NodeKind::Rectangle, parent: page, index: 1, props: Box::new(props) }).unwrap();
        let r = render(&doc, page, 0);
        assert_eq!(pixel(&r, 125, 100), [0, 255, 0, 255], "cyan x yellow = green");
        assert_eq!(pixel(&r, 175, 100), [255, 255, 0, 255], "yellow over white stays yellow");
    }
}
