//! SVG import: parses SVG text with usvg and builds layers.
//!
//! - The document becomes a FRAME (the SVG viewport); `<g>` become GROUPs, paths
//!   become VECTORs with fills, strokes and gradients, images become rectangles
//!   with image fills, text is converted to paths by usvg (installed fonts).
//! - Transforms (including viewBox) are baked into the path data, so scaled,
//!   skewed and rotated groups keep their look.
//! - Group opacity, blend mode, clip paths (as a mask layer) and simple filters
//!   (blur, drop shadow) are kept. SVG masks, patterns and other filters are ignored.

use crate::commands::NodeSpec;
use fg_model::{Color, ColorStop, Effect, Gradient, ImagePaint, NodeKind, Paint, PropsPatch, StrokeCap, StrokeJoin, VectorPath, WindingRule};
use kurbo::{Affine, BezPath, Point, Shape as _, Vec2};
use usvg::tiny_skia_path::PathSegment;

/// Parses `svg` into a layer tree. `add_image` stores embedded images in the
/// document and returns their hash. Returns the root FRAME spec.
pub fn svg_to_spec(svg: &str, name: &str, add_image: &mut dyn FnMut(Vec<u8>) -> Option<String>) -> Result<NodeSpec, String> {
    let mut opts = usvg::Options::default();
    if svg.contains("<text") {
        // Text needs fonts to be converted into paths.
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        opts.fontdb = std::sync::Arc::new(db);
    }
    let tree = usvg::Tree::from_str(svg, &opts).map_err(|e| format!("invalid SVG: {e}"))?;
    let size = tree.size();
    let mut conv = Conv { add_image };
    let children = conv.group_children(tree.root());
    Ok(NodeSpec {
        kind: NodeKind::Frame,
        reference: None,
        props: PropsPatch {
            name: Some(name.to_string()),
            width: Some(size.width() as f64),
            height: Some(size.height() as f64),
            fills: Some(vec![]),
            clips_content: Some(true),
            ..Default::default()
        },
        children,
    })
}

struct Conv<'a> {
    add_image: &'a mut dyn FnMut(Vec<u8>) -> Option<String>,
}

fn affine(t: usvg::tiny_skia_path::Transform) -> Affine {
    Affine::new([t.sx as f64, t.ky as f64, t.kx as f64, t.sy as f64, t.tx as f64, t.ty as f64])
}

fn to_figma(t: Affine) -> fg_model::Transform {
    let c = t.as_coeffs();
    [[c[0], c[2], c[4]], [c[1], c[3], c[5]]]
}

fn bez(path: &usvg::tiny_skia_path::Path, t: Affine) -> BezPath {
    let p = |p: usvg::tiny_skia_path::Point| t * Point::new(p.x as f64, p.y as f64);
    let mut out = BezPath::new();
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(a) => out.move_to(p(a)),
            PathSegment::LineTo(a) => out.line_to(p(a)),
            PathSegment::QuadTo(a, b) => out.quad_to(p(a), p(b)),
            PathSegment::CubicTo(a, b, c) => out.curve_to(p(a), p(b), p(c)),
            PathSegment::Close => out.close_path(),
        }
    }
    out
}

fn blend(mode: usvg::BlendMode) -> fg_model::BlendMode {
    use fg_model::BlendMode as B;
    use usvg::BlendMode as U;
    match mode {
        U::Normal => B::PassThrough,
        U::Multiply => B::Multiply,
        U::Screen => B::Screen,
        U::Overlay => B::Overlay,
        U::Darken => B::Darken,
        U::Lighten => B::Lighten,
        U::ColorDodge => B::ColorDodge,
        U::ColorBurn => B::ColorBurn,
        U::HardLight => B::HardLight,
        U::SoftLight => B::SoftLight,
        U::Difference => B::Difference,
        U::Exclusion => B::Exclusion,
        U::Hue => B::Hue,
        U::Saturation => B::Saturation,
        U::Color => B::Color,
        U::Luminosity => B::Luminosity,
    }
}

fn color(c: usvg::Color, alpha: f32) -> Color {
    Color { r: c.red as f32 / 255.0, g: c.green as f32 / 255.0, b: c.blue as f32 / 255.0, a: alpha }
}

/// Layer effects from simple filters: a blur, or the shadow chain (blur of the
/// alpha, offset, flood, composite) or `feDropShadow`.
fn effects(g: &usvg::Group) -> Vec<Effect> {
    use usvg::filter::{Input, Kind};
    let mut out = Vec::new();
    for f in g.filters() {
        let prims = f.primitives();
        let mut i = 0;
        while i < prims.len() {
            match prims[i].kind() {
                Kind::GaussianBlur(b) if matches!(b.input(), Input::SourceAlpha) => {
                    // Shadow chain: blur(alpha), offset, flood, composite.
                    if let (Some(Kind::Offset(o)), Some(Kind::Flood(fl))) = (prims.get(i + 1).map(|p| p.kind()), prims.get(i + 2).map(|p| p.kind())) {
                        out.push(Effect::DropShadow {
                            color: color(fl.color(), fl.opacity().get()),
                            offset: fg_model::Vector { x: o.dx() as f64, y: o.dy() as f64 },
                            radius: b.std_dev_x().get() as f64 * 2.0,
                            spread: 0.0,
                            visible: true,
                        });
                        i += 3;
                    }
                }
                Kind::GaussianBlur(b) => {
                    out.push(Effect::LayerBlur { radius: b.std_dev_x().get() as f64 * 2.0, visible: true });
                }
                Kind::DropShadow(d) => {
                    out.push(Effect::DropShadow {
                        color: color(d.color(), d.opacity().get()),
                        offset: fg_model::Vector { x: d.dx() as f64, y: d.dy() as f64 },
                        radius: d.std_dev_x().get() as f64 * 2.0,
                        spread: 0.0,
                        visible: true,
                    });
                }
                _ => {}
            }
            i += 1;
        }
    }
    out
}

impl Conv<'_> {
    fn group_children(&mut self, g: &usvg::Group) -> Vec<NodeSpec> {
        let mut out = Vec::new();
        for c in g.children() {
            match c {
                usvg::Node::Group(sub) => out.extend(self.group(sub, "Group")),
                usvg::Node::Path(p) => out.extend(self.path(p)),
                usvg::Node::Image(i) => out.extend(self.image(i)),
                usvg::Node::Text(t) => out.extend(self.group(t.flattened(), "Text")),
            }
        }
        out
    }

    fn group(&mut self, g: &usvg::Group, default_name: &str) -> Option<NodeSpec> {
        let mut children = self.group_children(g);
        if children.is_empty() {
            return None;
        }
        if let Some(clip) = g.clip_path() {
            // The clip shape becomes a mask layer under the content.
            let mut path = BezPath::new();
            // Clip paths have their own root: place them with the group's transform.
            collect_paths(clip.root(), affine(g.abs_transform()) * affine(clip.transform()), &mut path);
            if !path.elements().is_empty() {
                let mask = vector_spec("Mask", &path, WindingRule::Nonzero, None, None);
                if let Some(mut m) = mask {
                    m.props.is_mask = Some(true);
                    m.props.fills = Some(vec![Paint::solid(Color::BLACK)]);
                    children.insert(0, m);
                }
            }
        }
        let name = if g.id().is_empty() { default_name.to_string() } else { g.id().to_string() };
        let mut props = PropsPatch { name: Some(name), ..Default::default() };
        if g.opacity().get() < 1.0 {
            props.opacity = Some(g.opacity().get() as f64);
        }
        if g.blend_mode() != usvg::BlendMode::Normal {
            props.blend_mode = Some(blend(g.blend_mode()));
        }
        let fx = effects(g);
        if !fx.is_empty() {
            props.effects = Some(fx);
        }
        Some(NodeSpec { kind: NodeKind::Group, reference: None, props, children })
    }

    fn path(&mut self, p: &usvg::Path) -> Option<NodeSpec> {
        if !p.is_visible() {
            return None;
        }
        let t = affine(p.abs_transform());
        let path = bez(p.data(), t);
        if path.elements().len() < 2 {
            return None;
        }
        let bounds = path.bounding_box();
        let rule = match p.fill().map(|f| f.rule()) {
            Some(usvg::FillRule::EvenOdd) => WindingRule::Evenodd,
            _ => WindingRule::Nonzero,
        };
        let fills: Vec<Paint> = p.fill().and_then(|f| paint(f.paint(), f.opacity().get(), t, bounds)).into_iter().collect();
        let mut spec = vector_spec(if p.id().is_empty() { "Vector" } else { p.id() }, &path, rule, Some(fills), None)?;
        if let Some(s) = p.stroke() {
            let scale = t.determinant().abs().sqrt();
            let strokes: Vec<Paint> = paint(s.paint(), s.opacity().get(), t, bounds).into_iter().collect();
            if !strokes.is_empty() {
                spec.props.strokes = Some(strokes);
                spec.props.stroke_weight = Some(s.width().get() as f64 * scale);
                spec.props.stroke_align = Some(fg_model::StrokeAlign::Center);
                spec.props.stroke_cap = Some(match s.linecap() {
                    usvg::LineCap::Butt => StrokeCap::None,
                    usvg::LineCap::Round => StrokeCap::Round,
                    usvg::LineCap::Square => StrokeCap::Square,
                });
                spec.props.stroke_join = Some(match s.linejoin() {
                    usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => StrokeJoin::Miter,
                    usvg::LineJoin::Round => StrokeJoin::Round,
                    usvg::LineJoin::Bevel => StrokeJoin::Bevel,
                });
                if let Some(d) = s.dasharray() {
                    spec.props.dash_pattern = Some(d.iter().map(|v| *v as f64 * scale).collect());
                }
            }
        }
        Some(spec)
    }

    fn image(&mut self, i: &usvg::Image) -> Option<NodeSpec> {
        if !i.is_visible() {
            return None;
        }
        let bytes = match i.kind() {
            usvg::ImageKind::PNG(b) | usvg::ImageKind::JPEG(b) | usvg::ImageKind::GIF(b) | usvg::ImageKind::WEBP(b) => b.as_ref().clone(),
            usvg::ImageKind::SVG(_) => return None,
        };
        let hash = (self.add_image)(bytes)?;
        let size = i.size();
        let t = affine(i.abs_transform());
        // Decompose into position, size and rotation (rotation is around the center).
        let c = t.as_coeffs();
        let (w, h) = (size.width() as f64 * Vec2::new(c[0], c[1]).hypot(), size.height() as f64 * Vec2::new(c[2], c[3]).hypot());
        let center = t * Point::new(size.width() as f64 / 2.0, size.height() as f64 / 2.0);
        let rotation = c[1].atan2(c[0]).to_degrees();
        Some(NodeSpec {
            kind: NodeKind::Rectangle,
            reference: None,
            props: PropsPatch {
                name: Some(if i.id().is_empty() { "Image".into() } else { i.id().to_string() }),
                x: Some(center.x - w / 2.0),
                y: Some(center.y - h / 2.0),
                width: Some(w),
                height: Some(h),
                rotation: (rotation.abs() > 1e-6).then_some(rotation),
                fills: Some(vec![Paint::Image(ImagePaint::new(hash))]),
                ..Default::default()
            },
            children: vec![],
        })
    }
}

fn collect_paths(g: &usvg::Group, base: Affine, out: &mut BezPath) {
    for c in g.children() {
        match c {
            usvg::Node::Group(sub) => collect_paths(sub, base, out),
            usvg::Node::Path(p) => out.extend(bez(p.data(), base * affine(p.abs_transform())).iter()),
            _ => {}
        }
    }
}

/// A VECTOR at the root space of the SVG; the engine moves its box onto the paths.
fn vector_spec(name: &str, path: &BezPath, rule: WindingRule, fills: Option<Vec<Paint>>, strokes: Option<Vec<Paint>>) -> Option<NodeSpec> {
    if path.elements().len() < 2 {
        return None;
    }
    Some(NodeSpec {
        kind: NodeKind::Vector,
        reference: None,
        props: PropsPatch {
            name: Some(name.to_string()),
            vector_paths: Some(vec![VectorPath { data: fg_model::path_to_svg(path), winding_rule: rule }]),
            fills: Some(fills.unwrap_or_default()),
            strokes: Some(strokes.unwrap_or_default()),
            ..Default::default()
        },
        children: vec![],
    })
}

/// Converts an SVG paint. `t` maps the path's space to the SVG root; `bounds`
/// is the path's bounding box in root space (the vector's box after import).
fn paint(p: &usvg::Paint, opacity: f32, t: Affine, bounds: kurbo::Rect) -> Option<Paint> {
    match p {
        usvg::Paint::Color(c) => Some(Paint::Solid { color: color(*c, 1.0), opacity: opacity as f64, visible: true }),
        usvg::Paint::LinearGradient(g) => {
            let m = t * affine(g.transform());
            let (p1, p2) = (Point::new(g.x1() as f64, g.y1() as f64), Point::new(g.x2() as f64, g.y2() as f64));
            let d = p2 - p1;
            if d.hypot() < 1e-9 {
                return None;
            }
            let lin = Affine::new([m.as_coeffs()[0], m.as_coeffs()[1], m.as_coeffs()[2], m.as_coeffs()[3], 0.0, 0.0]);
            let gu = lin * Point::new(d.x, d.y);
            let gv = lin * Point::new(-d.y, d.x);
            let o = m * p1 - Vec2::new(gv.x, gv.y) * 0.5;
            gradient(Paint::GradientLinear, g.stops(), opacity, Affine::new([gu.x, gu.y, gv.x, gv.y, o.x, o.y]), bounds)
        }
        usvg::Paint::RadialGradient(g) => {
            let m = t * affine(g.transform());
            let r = g.r().get() as f64;
            let c = Point::new(g.cx() as f64, g.cy() as f64);
            let co = m.as_coeffs();
            let lin = Affine::new([co[0], co[1], co[2], co[3], 0.0, 0.0]);
            let gu = lin * Point::new(2.0 * r, 0.0);
            let gv = lin * Point::new(0.0, 2.0 * r);
            let o = m * c - Vec2::new(gu.x + gv.x, gu.y + gv.y) * 0.5;
            gradient(Paint::GradientRadial, g.stops(), opacity, Affine::new([gu.x, gu.y, gv.x, gv.y, o.x, o.y]), bounds)
        }
        usvg::Paint::Pattern(_) => None,
    }
}

/// `unit_to_root` maps gradient space (the unit gradient) to the SVG root.
fn gradient(make: fn(Gradient) -> Paint, stops: &[usvg::Stop], opacity: f32, unit_to_root: Affine, bounds: kurbo::Rect) -> Option<Paint> {
    if !unit_to_root.determinant().is_normal() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        // Degenerate boxes (straight lines) can't carry a gradient: use the first stop.
        return stops.first().map(|s| Paint::Solid { color: color(s.color(), s.opacity().get()), opacity: opacity as f64, visible: true });
    }
    // Figma: box (0..1) -> gradient space; the layer's local space starts at the bounds' corner.
    let local = Affine::translate((-bounds.x0, -bounds.y0)) * unit_to_root;
    let gt = local.inverse() * Affine::scale_non_uniform(bounds.width(), bounds.height());
    Some(make(Gradient {
        gradient_stops: stops.iter().map(|s| ColorStop { position: s.offset().get() as f64, color: color(s.color(), s.opacity().get()) }).collect(),
        gradient_transform: to_figma(gt),
        opacity: opacity as f64,
        visible: true,
    }))
}

/// Size of an SVG document (width, height) without building layers.
pub fn svg_size(svg: &str) -> Option<(f64, f64)> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let s = tree.size();
    Some((s.width() as f64, s.height() as f64))
}
