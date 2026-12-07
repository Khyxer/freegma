//! SVG export: turns a node (or a page) into an SVG document that mirrors
//! what the CPU renderer draws.
//!
//! - Text is converted to glyph outlines (Parley layout + skrifa), so the file
//!   doesn't depend on installed fonts.
//! - Shadows, inner shadows and layer blur are SVG filters; masks and frame
//!   clipping are `clipPath`s; images are embedded as data URIs.
//! - Angular gradients are approximated with 90 wedges and diamond gradients
//!   with four linear quadrants (SVG has neither). LINEAR_DODGE uses CSS
//!   `plus-lighter`, which not every SVG renderer knows. BACKGROUND_BLUR isn't
//!   exported (the canvas doesn't draw it either).
//! - Image fills as strokes, and angular/diamond gradients as strokes, fall
//!   back to a solid color.

use crate::cpu::outline;
use fg_model::{BlendMode, Color, Document, Effect, NodeId, NodeKind, Paint, Props, ScaleMode, StrokeAlign, StrokeCap, StrokeJoin};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::FileRef;
use skrifa::{GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::fmt::Write as _;
use vello_cpu::peniko::Fill;

/// An exported SVG document.
pub struct SvgExport {
    pub svg: String,
    pub width: f64,
    pub height: f64,
}

/// Page-space area exported for `id`: the render bounds rounded outwards.
pub fn export_bounds(doc: &Document, id: NodeId) -> anyhow::Result<Rect> {
    let node = doc.node(id)?;
    let bounds = match node.kind {
        NodeKind::Page => node
            .children
            .iter()
            .filter_map(|c| crate::render_bounds(doc, *c))
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0)),
        NodeKind::Document => anyhow::bail!("export a page or a node, not the document root"),
        _ => crate::render_bounds(doc, id).ok_or_else(|| anyhow::anyhow!("layer has no bounds"))?,
    };
    Ok(Rect::new(bounds.x0.floor(), bounds.y0.floor(), bounds.x1.ceil(), bounds.y1.ceil()))
}

/// Exports a node (or a whole page) as SVG, cropped to its export bounds.
pub fn export_svg(doc: &Document, id: NodeId) -> anyhow::Result<SvgExport> {
    let b = export_bounds(doc, id)?;
    let mut e = Emitter { doc, defs: String::new(), next: 0, ids: HashMap::new(), images: HashMap::new() };
    let parent_t = doc.get(id).and_then(|n| n.parent).map_or(Affine::IDENTITY, |p| doc.page_transform(p));
    let mut body = String::new();
    let wrapped = parent_t != Affine::IDENTITY;
    if wrapped {
        let _ = write!(body, r#"<g transform="{}">"#, matrix(parent_t));
    }
    e.node(id, parent_t, &mut body);
    if wrapped {
        body.push_str("</g>");
    }
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{}" height="{}" viewBox="{} {} {} {}" fill="none">"#,
        num(w),
        num(h),
        num(b.x0),
        num(b.y0),
        num(w),
        num(h)
    );
    if !e.defs.is_empty() {
        let _ = write!(svg, "<defs>{}</defs>", e.defs);
    }
    svg.push_str(&body);
    svg.push_str("</svg>");
    Ok(SvgExport { svg, width: w, height: h })
}

// ---- Formatting helpers -----------------------------------------------------

fn num(v: f64) -> String {
    let r = (v * 10000.0).round() / 10000.0 + 0.0;
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r:.4}").trim_end_matches('0').to_string() }
}

fn matrix(t: Affine) -> String {
    let c = t.as_coeffs();
    format!("matrix({} {} {} {} {} {})", num(c[0]), num(c[1]), num(c[2]), num(c[3]), num(c[4]), num(c[5]))
}

fn figma_affine(t: &fg_model::Transform) -> Affine {
    Affine::new([t[0][0], t[1][0], t[0][1], t[1][1], t[0][2], t[1][2]])
}

fn hex(c: Color) -> String {
    let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", u(c.r), u(c.g), u(c.b))
}

fn css_blend(mode: BlendMode) -> Option<&'static str> {
    Some(match mode {
        BlendMode::PassThrough | BlendMode::Normal => return None,
        BlendMode::LinearDodge => "plus-lighter",
        BlendMode::Darken => "darken",
        BlendMode::Multiply | BlendMode::LinearBurn => "multiply",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::Lighten => "lighten",
        BlendMode::Screen => "screen",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::Overlay => "overlay",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminosity",
    })
}

/// Linear interpolation of gradient stops (sorted).
fn sample(stops: &[(f64, Color)], t: f64) -> Color {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if t <= first.0 {
        return first.1;
    }
    if t >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-9);
            let k = ((t - w[0].0) / span) as f32;
            let (a, b) = (w[0].1, w[1].1);
            return Color { r: a.r + (b.r - a.r) * k, g: a.g + (b.g - a.g) * k, b: a.b + (b.b - a.b) * k, a: a.a + (b.a - a.a) * k };
        }
    }
    last.1
}

// ---- Emitter ----------------------------------------------------------------

struct Emitter<'a> {
    doc: &'a Document,
    defs: String,
    next: u32,
    /// Node ids already used (names are made unique).
    ids: HashMap<String, u32>,
    /// image hash -> def id
    images: HashMap<String, String>,
}

/// How a paint is applied to a shape.
enum Paintable {
    /// `fill="..."` style attributes.
    Attr(String),
    /// Self-contained content in the layer's space, to be clipped to the shape.
    Composite(String),
}

impl Emitter<'_> {
    fn fresh(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("fg-{prefix}{}", self.next)
    }

    fn node_id(&mut self, name: &str) -> Option<String> {
        let clean: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let clean = clean.trim_matches('_').to_string();
        if clean.is_empty() || clean.starts_with("fg-") {
            return None;
        }
        let first = clean.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '-');
        let base = if first { format!("_{clean}") } else { clean };
        let n = self.ids.entry(base.clone()).or_insert(0);
        *n += 1;
        Some(if *n == 1 { base } else { format!("{base}_{}", *n - 1) })
    }

    fn node(&mut self, id: NodeId, parent_t: Affine, out: &mut String) {
        let Some(n) = self.doc.get(id) else { return };
        let p = &n.props;
        if !p.visible {
            return;
        }
        if matches!(n.kind, NodeKind::Document | NodeKind::Page) {
            for &c in &n.children {
                self.node(c, parent_t, out);
            }
            return;
        }
        let local = n.local_transform();
        let t = parent_t * local;
        let mut attrs = String::new();
        if let Some(i) = self.node_id(&p.name) {
            let _ = write!(attrs, r#" id="{i}""#);
        }
        if local != Affine::IDENTITY {
            let _ = write!(attrs, r#" transform="{}""#, matrix(local));
        }
        if p.opacity < 1.0 {
            let _ = write!(attrs, r#" opacity="{}""#, num(p.opacity.clamp(0.0, 1.0)));
        }
        if let Some(b) = css_blend(p.blend_mode) {
            let _ = write!(attrs, r#" style="mix-blend-mode:{b}""#);
        }
        let _ = write!(out, "<g{attrs}>");
        self.with_effects(n, t, out);
        out.push_str("</g>");
    }

    /// Shadows and layer blur around the node's content: one SVG filter that
    /// merges the shadows with the (blurred) layer, so importers see a single group.
    fn with_effects(&mut self, n: &fg_model::Node, t: Affine, out: &mut String) {
        let p = &n.props;
        let (w, h) = (p.width, p.height);
        let has_shape = !matches!(n.kind, NodeKind::Group | NodeKind::Text);
        let margin = p.effects.iter().map(Effect::outset).fold(0.0, f64::max) + p.stroke_weight * 2.0 + 2.0;
        let region = Rect::new(-margin, -margin, w + margin, h + margin);
        let inv = t.inverse().as_coeffs();
        // Shadow offsets are in page space: convert them to the layer's space.
        let to_local = |dx: f64, dy: f64| (inv[0] * dx + inv[2] * dy, inv[1] * dx + inv[3] * dy);

        // A spread on a shape grows its outline: that shadow is a blurred path of its own.
        let mut prims = String::new();
        let mut results: Vec<String> = Vec::new();
        for e in &p.effects {
            let Effect::DropShadow { color, offset, radius, spread, visible: true } = e else { continue };
            let (dx, dy) = to_local(offset.x, offset.y);
            if *spread != 0.0 && has_shape && n.kind != NodeKind::Vector {
                let grown = outline(self.doc, n, *spread).0;
                let f = self.blur_filter(*radius, region);
                let _ = write!(
                    out,
                    r#"<path d="{}" transform="translate({} {})" fill="{}" fill-opacity="{}" filter="url(#{f})"/>"#,
                    fg_model::path_to_svg(&grown),
                    num(dx),
                    num(dy),
                    hex(*color),
                    num(color.a as f64)
                );
                continue;
            }
            let r = format!("s{}", results.len());
            let _ = write!(
                prims,
                r#"<feGaussianBlur in="SourceAlpha" stdDeviation="{}"/><feOffset dx="{}" dy="{}" result="o{r}"/><feFlood flood-color="{}" flood-opacity="{}"/><feComposite in2="o{r}" operator="in" result="{r}"/>"#,
                num(radius / 2.0),
                num(dx),
                num(dy),
                hex(*color),
                num(color.a as f64)
            );
            results.push(r);
        }
        let blur = p.effects.iter().find_map(|e| match e {
            Effect::LayerBlur { radius, visible: true } if *radius > 0.0 => Some(*radius),
            _ => None,
        });
        let mut source = "SourceGraphic";
        if let Some(r) = blur {
            let _ = write!(prims, r#"<feGaussianBlur in="SourceGraphic" stdDeviation="{}" result="blur"/>"#, num(r / 2.0));
            source = "blur";
        }
        if results.is_empty() && blur.is_none() {
            self.content(n, t, out);
            return;
        }
        if !results.is_empty() {
            prims.push_str("<feMerge>");
            for r in &results {
                let _ = write!(prims, r#"<feMergeNode in="{r}"/>"#);
            }
            let _ = write!(prims, r#"<feMergeNode in="{source}"/></feMerge>"#);
        }
        let f = self.fresh("f");
        let _ = write!(
            self.defs,
            r#"<filter id="{f}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB">{prims}</filter>"#,
            num(region.x0),
            num(region.y0),
            num(region.width()),
            num(region.height())
        );
        let _ = write!(out, r##"<g filter="url(#{f})">"##);
        self.content(n, t, out);
        out.push_str("</g>");
    }

    fn blur_filter(&mut self, radius: f64, region: Rect) -> String {
        let f = self.fresh("f");
        let _ = write!(
            self.defs,
            r#"<filter id="{f}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="{}"/></filter>"#,
            num(region.x0),
            num(region.y0),
            num(region.width()),
            num(region.height()),
            num(radius / 2.0)
        );
        f
    }

    /// A shape's element (without closing), e.g. `<rect width="10" height="5"`.
    fn shape_tag(&self, n: &fg_model::Node, path: &BezPath) -> String {
        let p = &n.props;
        let (w, h) = (p.width, p.height);
        let radii = p.corner_radii();
        match n.kind {
            NodeKind::Ellipse if w > 0.0 && h > 0.0 => {
                format!(r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}""#, num(w / 2.0), num(h / 2.0), num(w / 2.0), num(h / 2.0))
            }
            NodeKind::Rectangle | NodeKind::Frame | NodeKind::Component | NodeKind::ComponentSet | NodeKind::Instance if w > 0.0 && h > 0.0 => {
                if radii.iter().all(|r| *r <= 0.0) {
                    format!(r#"<rect width="{}" height="{}""#, num(w), num(h))
                } else if radii.iter().all(|r| *r == radii[0]) {
                    let r = radii[0].min(w.min(h) / 2.0);
                    format!(r#"<rect width="{}" height="{}" rx="{}""#, num(w), num(h), num(r))
                } else {
                    format!(r#"<path d="{}""#, fg_model::path_to_svg(path))
                }
            }
            _ => format!(r#"<path d="{}""#, fg_model::path_to_svg(path)),
        }
    }

    fn clip_path(&mut self, geom: &str, rule: Fill) -> String {
        let id = self.fresh("c");
        let cr = if rule == Fill::EvenOdd { "evenodd" } else { "nonzero" };
        let _ = write!(self.defs, r#"<clipPath id="{id}">{geom} clip-rule="{cr}"/></clipPath>"#);
        id
    }

    /// Fills, inner shadows, children, text and strokes of a node.
    fn content(&mut self, n: &fg_model::Node, t: Affine, out: &mut String) {
        let p = &n.props;
        let (w, h) = (p.width, p.height);
        let has_shape = !matches!(n.kind, NodeKind::Group | NodeKind::Text);
        let (path, rule) = outline(self.doc, n, 0.0);
        let geom = if has_shape && !path.elements().is_empty() { Some(self.shape_tag(n, &path)) } else { None };
        let fill_rule = if rule == Fill::EvenOdd { r#" fill-rule="evenodd""# } else { "" };
        if let Some(geom) = &geom {
            for paint in p.fills.iter().filter(|f| f.is_visible()) {
                self.paint_fill(paint, w, h, geom, rule, fill_rule, out);
            }
            for e in &p.effects {
                if let Effect::InnerShadow { color, offset, radius, spread, visible: true } = e {
                    self.inner_shadow(n, t, geom, &path, rule, *color, (offset.x, offset.y), *radius, *spread, out);
                }
            }
        }

        if !n.children.is_empty() && n.kind != NodeKind::BooleanOperation {
            let clips = n.kind.is_frame_like() && p.clips_content && geom.is_some();
            if clips {
                let c = self.clip_path(geom.as_deref().unwrap_or_default(), rule);
                let _ = write!(out, r##"<g clip-path="url(#{c})">"##);
            }
            let mut masks = 0;
            for &c in &n.children {
                if let Some(cn) = self.doc.get(c)
                    && cn.props.is_mask
                    && cn.props.visible
                {
                    let (mask, mask_rule) = outline(self.doc, cn, 0.0);
                    let id = self.fresh("c");
                    let cr = if mask_rule == Fill::EvenOdd { "evenodd" } else { "nonzero" };
                    let _ = write!(
                        self.defs,
                        r#"<clipPath id="{id}"><path d="{}" transform="{}" clip-rule="{cr}"/></clipPath>"#,
                        fg_model::path_to_svg(&mask),
                        matrix(cn.local_transform())
                    );
                    let _ = write!(out, r##"<g clip-path="url(#{id})">"##);
                    masks += 1;
                    continue;
                }
                self.node(c, t, out);
            }
            for _ in 0..masks {
                out.push_str("</g>");
            }
            if clips {
                out.push_str("</g>");
            }
        }

        if n.kind == NodeKind::Text && !p.characters.is_empty() {
            self.text(p, out);
        }

        if let Some(geom) = &geom
            && !p.strokes.is_empty()
            && p.stroke_weight > 0.0
        {
            let align = if n.kind == NodeKind::Vector && fg_model::has_open_subpath(&path) { StrokeAlign::Center } else { p.stroke_align };
            self.strokes(p, geom, &path, rule, align, out);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inner_shadow(&mut self, n: &fg_model::Node, t: Affine, geom: &str, path: &BezPath, rule: Fill, color: Color, (dx, dy): (f64, f64), radius: f64, spread: f64, out: &mut String) {
        let (w, h) = (n.props.width, n.props.height);
        let m = radius * 3.0 + dx.abs() + dy.abs() + spread.abs() + 1.0;
        let mut source = Rect::new(-m, -m, w + m, h + m).to_path(0.1);
        source.extend(outline(self.doc, n, -spread).0.iter());
        let _ = path;
        let c = self.clip_path(geom, rule);
        let inv = t.inverse().as_coeffs();
        let (lx, ly) = (inv[0] * dx + inv[2] * dy, inv[1] * dx + inv[3] * dy);
        let region = Rect::new(-m * 2.0, -m * 2.0, w + m * 2.0, h + m * 2.0);
        let f = self.blur_filter(radius, region);
        let _ = write!(
            out,
            r##"<g clip-path="url(#{c})"><path d="{}" transform="translate({} {})" fill="{}" fill-opacity="{}" fill-rule="evenodd" filter="url(#{f})"/></g>"##,
            fg_model::path_to_svg(&source),
            num(lx),
            num(ly),
            hex(color),
            num(color.a as f64)
        );
    }

    /// Emits `geom` painted with `paint`.
    #[allow(clippy::too_many_arguments)]
    fn paint_fill(&mut self, paint: &Paint, w: f64, h: f64, geom: &str, rule: Fill, fill_rule: &str, out: &mut String) {
        match self.paintable(paint, w, h) {
            Some(Paintable::Attr(a)) => {
                let _ = write!(out, "{geom} {a}{fill_rule}/>");
            }
            Some(Paintable::Composite(body)) => {
                let c = self.clip_path(geom, rule);
                let _ = write!(out, r##"<g clip-path="url(#{c})">{body}</g>"##);
            }
            None => {}
        }
    }

    fn paintable(&mut self, paint: &Paint, w: f64, h: f64) -> Option<Paintable> {
        match paint {
            Paint::Solid { color, opacity, .. } => {
                let a = color.a as f64 * opacity;
                Some(Paintable::Attr(attr_solid("fill", *color, a)))
            }
            Paint::Image(img) => self.image_paint(img, w, h),
            _ => {
                let g = paint.gradient()?;
                let mut stops: Vec<(f64, Color)> = g.gradient_stops.iter().filter(|s| s.position.is_finite()).map(|s| (s.position.clamp(0.0, 1.0), s.color)).collect();
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                let opacity = g.opacity.clamp(0.0, 1.0);
                match stops.as_slice() {
                    [] => return None,
                    [(_, c)] => return Some(Paintable::Attr(attr_solid("fill", *c, c.a as f64 * opacity))),
                    _ => {}
                }
                let to_local = Affine::scale_non_uniform(w, h) * figma_affine(&g.gradient_transform).inverse();
                if !to_local.determinant().is_normal() {
                    return None;
                }
                let stop_els = |stops: &[(f64, Color)]| -> String {
                    stops
                        .iter()
                        .map(|(o, c)| format!(r#"<stop offset="{}" stop-color="{}" stop-opacity="{}"/>"#, num(*o), hex(*c), num(c.a as f64 * opacity)))
                        .collect()
                };
                match paint {
                    Paint::GradientLinear(_) | Paint::GradientRadial(_) => {
                        let id = self.fresh("g");
                        let tag = if matches!(paint, Paint::GradientLinear(_)) {
                            r#"linearGradient x1="0" y1="0.5" x2="1" y2="0.5""#
                        } else {
                            r#"radialGradient cx="0.5" cy="0.5" r="0.5""#
                        };
                        let kind = tag.split(' ').next().unwrap_or("linearGradient");
                        let _ = write!(self.defs, r#"<{tag} id="{id}" gradientUnits="userSpaceOnUse" gradientTransform="{}">{}</{kind}>"#, matrix(to_local), stop_els(&stops));
                        Some(Paintable::Attr(format!(r##"fill="url(#{id})""##)))
                    }
                    Paint::GradientAngular(_) => {
                        const N: usize = 90;
                        let mut body = format!(r#"<g transform="{}">"#, matrix(to_local));
                        let step = std::f64::consts::TAU / N as f64;
                        for i in 0..N {
                            let (a0, a1) = (i as f64 * step, (i + 1) as f64 * step + step * 0.5);
                            let c = sample(&stops, (i as f64 + 0.5) / N as f64);
                            let pt = |a: f64| (0.5 + a.cos(), 0.5 + a.sin());
                            let (p0, p1) = (pt(a0), pt(a1));
                            let _ = write!(
                                body,
                                r#"<path d="M 0.5 0.5 L {} {} L {} {} Z" fill="{}" fill-opacity="{}"/>"#,
                                num(p0.0),
                                num(p0.1),
                                num(p1.0),
                                num(p1.1),
                                hex(c),
                                num(c.a as f64 * opacity)
                            );
                        }
                        body.push_str("</g>");
                        Some(Paintable::Composite(body))
                    }
                    Paint::GradientDiamond(_) => {
                        let mut body = format!(r#"<g transform="{}">"#, matrix(to_local));
                        let big = 1.0e3;
                        for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
                            let id = self.fresh("g");
                            let _ = write!(
                                self.defs,
                                r#"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="0.5" y1="0.5" x2="{}" y2="{}">{}</linearGradient>"#,
                                num(0.5 + sx * 0.25),
                                num(0.5 + sy * 0.25),
                                stop_els(&stops)
                            );
                            let _ = write!(
                                body,
                                r##"<path d="M 0.5 0.5 L {} 0.5 L {} {} L 0.5 {} Z" fill="url(#{id})"/>"##,
                                num(0.5 + sx * big),
                                num(0.5 + sx * big),
                                num(0.5 + sy * big),
                                num(0.5 + sy * big)
                            );
                        }
                        body.push_str("</g>");
                        Some(Paintable::Composite(body))
                    }
                    _ => None,
                }
            }
        }
    }

    fn image_def(&mut self, hash: &str) -> Option<(String, f64, f64)> {
        let asset = self.doc.image(hash)?;
        let (iw, ih) = (asset.width as f64, asset.height as f64);
        if let Some(id) = self.images.get(hash) {
            return Some((id.clone(), iw, ih));
        }
        let mime = match asset.ext {
            "jpg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            _ => "image/png",
        };
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(&asset.bytes);
        let id = self.fresh("i");
        let _ = write!(self.defs, r#"<image id="{id}" width="{iw}" height="{ih}" preserveAspectRatio="none" href="data:{mime};base64,{data}"/>"#);
        self.images.insert(hash.to_string(), id.clone());
        Some((id, iw, ih))
    }

    fn image_paint(&mut self, img: &fg_model::ImagePaint, w: f64, h: f64) -> Option<Paintable> {
        let Some((id, iw, ih)) = self.image_def(&img.image_hash) else {
            // Missing image: neutral placeholder, like the canvas.
            return Some(Paintable::Attr(attr_solid("fill", Color::from_hex_u32(0xE5E5E5), img.opacity)));
        };
        let opacity = img.opacity.clamp(0.0, 1.0);
        let op = if opacity < 1.0 { format!(r#" opacity="{}""#, num(opacity)) } else { String::new() };
        let centered = |s: f64| Affine::translate(((w - iw * s) / 2.0, (h - ih * s) / 2.0)) * Affine::scale(s);
        let to_local = match img.scale_mode {
            ScaleMode::Fill => centered((w / iw).max(h / ih)),
            ScaleMode::Fit => centered((w / iw).min(h / ih)),
            ScaleMode::Crop => {
                let m = figma_affine(&img.image_transform);
                if !m.determinant().is_normal() {
                    return None;
                }
                Affine::scale_non_uniform(w, h) * m.inverse() * Affine::scale_non_uniform(1.0 / iw, 1.0 / ih)
            }
            ScaleMode::Tile => {
                let sf = img.scaling_factor.max(0.01);
                let pat = self.fresh("p");
                let _ = write!(
                    self.defs,
                    r##"<pattern id="{pat}" patternUnits="userSpaceOnUse" width="{}" height="{}"><use href="#{id}" transform="scale({})"{op}/></pattern>"##,
                    num(iw * sf),
                    num(ih * sf),
                    num(sf)
                );
                return Some(Paintable::Attr(format!(r##"fill="url(#{pat})""##)));
            }
        };
        if !to_local.determinant().is_normal() {
            return None;
        }
        Some(Paintable::Composite(format!(r##"<use href="#{id}" transform="{}"{op}/>"##, matrix(to_local))))
    }

    fn stroke_attrs(p: &Props, width: f64) -> String {
        let cap = match p.stroke_cap {
            StrokeCap::None => "butt",
            StrokeCap::Round => "round",
            StrokeCap::Square => "square",
        };
        let join = match p.stroke_join {
            StrokeJoin::Miter => "miter",
            StrokeJoin::Bevel => "bevel",
            StrokeJoin::Round => "round",
        };
        let mut s = format!(r#" stroke-width="{}" stroke-linecap="{cap}" stroke-linejoin="{join}""#, num(width));
        let dashes: Vec<f64> = p.dash_pattern.iter().copied().filter(|d| d.is_finite() && *d >= 0.0).collect();
        if dashes.iter().sum::<f64>() > 0.0 {
            let list: Vec<String> = dashes.iter().map(|d| num(*d)).collect();
            let _ = write!(s, r#" stroke-dasharray="{}""#, list.join(" "));
        }
        s
    }

    fn strokes(&mut self, p: &Props, geom: &str, path: &BezPath, rule: Fill, align: StrokeAlign, out: &mut String) {
        let (w, h, weight) = (p.width, p.height, p.stroke_weight);
        let width = if align == StrokeAlign::Center { weight } else { weight * 2.0 };
        let attrs = Self::stroke_attrs(p, width);
        let mut clip = None;
        match align {
            StrokeAlign::Center => {}
            StrokeAlign::Inside => clip = Some(self.clip_path(geom, rule)),
            StrokeAlign::Outside => {
                let m = weight * 2.0 + 1.0;
                let mut outside = Rect::new(-m, -m, w + m, h + m).to_path(0.1);
                outside.extend(path.iter());
                let id = self.fresh("c");
                let _ = write!(self.defs, r#"<clipPath id="{id}"><path d="{}" clip-rule="evenodd"/></clipPath>"#, fg_model::path_to_svg(&outside));
                clip = Some(id);
            }
        }
        if let Some(c) = &clip {
            let _ = write!(out, r##"<g clip-path="url(#{c})">"##);
        }
        for paint in p.strokes.iter().filter(|s| s.is_visible()) {
            let attr = match self.paintable(paint, w, h) {
                Some(Paintable::Attr(a)) => a.replacen("fill", "stroke", 1).replace("fill-opacity", "stroke-opacity"),
                // Angular, diamond and image strokes: a representative solid color.
                Some(Paintable::Composite(_)) => {
                    let c = paint.primary_color();
                    attr_solid("stroke", c, c.a as f64 * paint.opacity())
                }
                None => continue,
            };
            let _ = write!(out, r#"{geom} fill="none" {attr}{attrs}/>"#);
        }
        if clip.is_some() {
            out.push_str("</g>");
        }
    }

    // ---- Text ---------------------------------------------------------------

    fn text(&mut self, p: &Props, out: &mut String) {
        let layout = crate::text::layout(p);
        let shifts = crate::text::LineShifts::of(p, &layout);
        let groups = std::iter::once((0u32, &p.fills))
            .chain(p.text_style_ranges.iter().enumerate().filter_map(|(i, r)| r.style.fills.as_ref().map(|f| (i as u32 + 1, f))));
        for (brush, fills) in groups {
            let path = glyph_path(&layout, &shifts, brush);
            if path.elements().is_empty() {
                continue;
            }
            let d = fg_model::path_to_svg(&path);
            let geom = format!(r#"<path d="{d}""#);
            for paint in fills.iter().filter(|f| f.is_visible()) {
                self.paint_fill(paint, p.width, p.height, &geom, Fill::NonZero, "", out);
            }
        }
    }
}

fn attr_solid(kind: &str, c: Color, alpha: f64) -> String {
    let a = alpha.clamp(0.0, 1.0);
    if a >= 0.9999 { format!(r#"{kind}="{}""#, hex(c)) } else { format!(r#"{kind}="{}" {kind}-opacity="{}""#, hex(c), num(a)) }
}

/// Collects glyph outlines (y down) into a `BezPath`.
struct Pen<'a> {
    path: &'a mut BezPath,
    t: Affine,
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.t * Point::new(x as f64, y as f64));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.t * Point::new(x as f64, y as f64));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path.quad_to(self.t * Point::new(cx0 as f64, cy0 as f64), self.t * Point::new(x as f64, y as f64));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.curve_to(
            self.t * Point::new(cx0 as f64, cy0 as f64),
            self.t * Point::new(cx1 as f64, cy1 as f64),
            self.t * Point::new(x as f64, y as f64),
        );
    }
    fn close(&mut self) {
        self.path.close_path();
    }
}

/// Outlines of the glyphs (and underlines/strikethroughs) of `layout` that use
/// `brush`, in the text layer's local space.
pub fn glyph_path(layout: &crate::text::TextLayout, shifts: &crate::text::LineShifts, brush: u32) -> BezPath {
    let mut path = BezPath::new();
    for (i, line) in layout.lines().enumerate() {
        let dy = shifts.line(i) as f64;
        for item in line.items() {
            let parley::PositionedLayoutItem::GlyphRun(run) = item else { continue };
            let style = run.style();
            if style.brush != brush {
                continue;
            }
            let r = run.run();
            let font = r.font();
            let coords: Vec<NormalizedCoord> = r.normalized_coords().iter().map(|c| NormalizedCoord::from_bits(c.to_bits())).collect();
            let size = Size::new(r.font_size());
            let font_ref = FileRef::new(font.data.as_ref()).ok().and_then(|f| match f {
                FileRef::Font(f) => Some(f),
                FileRef::Collection(c) => c.get(font.index).ok(),
            });
            if let Some(font_ref) = font_ref {
                let outlines = font_ref.outline_glyphs();
                for g in run.positioned_glyphs() {
                    let Some(glyph) = outlines.get(GlyphId::new(g.id)) else { continue };
                    // Glyph outlines are y up; the layout is y down.
                    let t = Affine::new([1.0, 0.0, 0.0, -1.0, g.x as f64, g.y as f64 + dy]);
                    let mut pen = Pen { path: &mut path, t };
                    let _ = glyph.draw(DrawSettings::unhinted(size, LocationRef::new(&coords)), &mut pen);
                }
            }
            let m = r.font_metrics();
            for (deco, offset, thickness) in [(&style.underline, m.underline_offset, m.underline_size), (&style.strikethrough, m.strikethrough_offset, m.strikethrough_size)] {
                if let Some(d) = deco {
                    let offset = d.offset.unwrap_or(offset) as f64;
                    let thickness = (d.size.unwrap_or(thickness) as f64).max(1.0 / 16.0);
                    let y = run.baseline() as f64 - offset + dy;
                    let x = run.offset() as f64;
                    path.extend(Rect::new(x, y, x + run.advance() as f64, y + thickness).path_elements(0.1));
                }
            }
        }
    }
    path
}

