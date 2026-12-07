//! Code export: CSS (or Tailwind classes) for a layer, like Figma's Dev Mode
//! inspect panel. Layout, background, border, radius, shadows, filters and
//! text properties; children are not included.

use fg_model::{
    BlendMode, Color, CounterAlign, Document, Effect, LayoutMode, LayoutPositioning, LayoutSizing, NodeId, NodeKind, Paint, PrimaryAlign,
    ScaleMode, StrokeAlign, TextAlign, TextAutoResize, TextCase, TextDecoration,
};
use kurbo::{Affine, Point};
use std::fmt::Write as _;

fn n(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0 + 0.0;
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r:.2}").trim_end_matches('0').to_string() }
}

fn px(v: f64) -> String {
    if v == 0.0 { "0".into() } else { format!("{}px", n(v)) }
}

fn color(c: Color, opacity: f64) -> String {
    let a = (c.a as f64 * opacity).clamp(0.0, 1.0);
    let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a >= 0.999 {
        format!("#{:02X}{:02X}{:02X}", u(c.r), u(c.g), u(c.b))
    } else {
        format!("rgba({}, {}, {}, {})", u(c.r), u(c.g), u(c.b), n(a))
    }
}

fn figma_affine(t: &fg_model::Transform) -> Affine {
    Affine::new([t[0][0], t[1][0], t[0][1], t[1][1], t[0][2], t[1][2]])
}

fn stops(g: &fg_model::Gradient, map: impl Fn(f64) -> f64) -> String {
    let mut s: Vec<_> = g.gradient_stops.iter().filter(|s| s.position.is_finite()).collect();
    s.sort_by(|a, b| a.position.total_cmp(&b.position));
    s.iter().map(|s| format!("{} {}%", color(s.color, g.opacity), n(map(s.position.clamp(0.0, 1.0)) * 100.0))).collect::<Vec<_>>().join(", ")
}

/// CSS for a paint used as a background layer.
fn background_layer(doc: &Document, paint: &Paint, w: f64, h: f64) -> Option<String> {
    let (w, h) = (w.max(1.0), h.max(1.0));
    Some(match paint {
        Paint::Solid { color: c, opacity, .. } => {
            let c = color(*c, *opacity);
            format!("linear-gradient({c}, {c})")
        }
        Paint::Image(img) => {
            let _ = doc;
            let size = match img.scale_mode {
                ScaleMode::Fill => "cover",
                ScaleMode::Fit => "contain",
                _ => "auto",
            };
            format!("url(image-{}.png) center / {size} no-repeat", &img.image_hash.chars().take(8).collect::<String>())
        }
        _ => {
            let g = paint.gradient()?;
            if g.gradient_stops.len() < 2 {
                return g.gradient_stops.first().map(|s| format!("linear-gradient({0}, {0})", color(s.color, g.opacity)));
            }
            let inv = figma_affine(&g.gradient_transform).inverse();
            if !inv.determinant().is_normal() {
                return None;
            }
            let at = |x: f64, y: f64| inv * Point::new(x, y);
            let px_of = |p: Point| Point::new(p.x * w, p.y * h);
            match paint {
                Paint::GradientLinear(_) => {
                    let (p0, p1) = (px_of(at(0.0, 0.5)), px_of(at(1.0, 0.5)));
                    let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
                    let angle = dx.atan2(-dy);
                    let (sin, cos) = (angle.sin(), angle.cos());
                    let len = (w * sin).abs() + (h * cos).abs();
                    let along = |p: Point| ((p.x - w / 2.0) * sin - (p.y - h / 2.0) * cos) / len.max(1e-6) + 0.5;
                    let (s0, s1) = (along(p0), along(p1));
                    format!("linear-gradient({}deg, {})", n(angle.to_degrees().rem_euclid(360.0)), stops(g, |t| s0 + t * (s1 - s0)))
                }
                Paint::GradientRadial(_) | Paint::GradientDiamond(_) => {
                    let c = px_of(at(0.5, 0.5));
                    let rx = px_of(at(1.0, 0.5)) - c;
                    let ry = px_of(at(0.5, 1.0)) - c;
                    format!(
                        "radial-gradient({}px {}px at {}px {}px, {})",
                        n(rx.hypot()),
                        n(ry.hypot()),
                        n(c.x),
                        n(c.y),
                        stops(g, |t| t)
                    )
                }
                _ => {
                    let c = px_of(at(0.5, 0.5));
                    let d = px_of(at(1.0, 0.5)) - c;
                    // CSS conic angles start at the top; ours at +x.
                    let from = d.y.atan2(d.x).to_degrees() + 90.0;
                    format!("conic-gradient(from {}deg at {}px {}px, {})", n(from.rem_euclid(360.0)), n(c.x), n(c.y), stops(g, |t| t))
                }
            }
        }
    })
}

fn blend(mode: BlendMode) -> Option<&'static str> {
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

/// CSS declarations (property, value) for a layer.
pub fn declarations(doc: &Document, id: NodeId) -> Vec<(String, String)> {
    let mut d: Vec<(String, String)> = Vec::new();
    let Some(node) = doc.get(id) else { return d };
    let p = &node.props;
    let mut add = |k: &str, v: String| d.push((k.to_string(), v));
    let parent = node.parent.and_then(|pid| doc.get(pid)).filter(|pn| !matches!(pn.kind, NodeKind::Page | NodeKind::Document));
    let in_flow = parent.is_some_and(|pn| pn.props.layout_mode != LayoutMode::None) && p.layout_positioning == LayoutPositioning::Auto;
    let (w, h) = (p.width, p.height);

    // Size and position.
    let parent_dir = parent.map(|pn| pn.props.layout_mode).unwrap_or(LayoutMode::None);
    let main_is_x = parent_dir == LayoutMode::Horizontal;
    let sizing = |s: LayoutSizing, is_x: bool, value: f64, add: &mut dyn FnMut(&str, String)| {
        let name = if is_x { "width" } else { "height" };
        match s {
            LayoutSizing::Hug => {}
            LayoutSizing::Fill if in_flow => {
                if is_x == main_is_x {
                    add("flex", "1 0 0".into());
                } else {
                    add("align-self", "stretch".into());
                }
            }
            _ => add(name, px(value)),
        }
    };
    let text_auto = node.kind == NodeKind::Text && p.text_auto_resize == TextAutoResize::WidthAndHeight;
    if !text_auto {
        sizing(p.layout_sizing_horizontal, true, w, &mut add);
        if !(node.kind == NodeKind::Text && p.text_auto_resize == TextAutoResize::Height) {
            sizing(p.layout_sizing_vertical, false, h, &mut add);
        }
    }
    if parent.is_some() && !in_flow {
        add("position", "absolute".into());
        add("left", px(p.x));
        add("top", px(p.y));
    }
    if p.rotation != 0.0 {
        add("transform", format!("rotate({}deg)", n(p.rotation)));
    }
    if node.kind.is_frame_like() || node.kind == NodeKind::Rectangle {
        // box-sizing keeps the width/height meaning of the design (strokes inside).
        add("box-sizing", "border-box".into());
    }

    // Auto layout.
    if node.kind.is_frame_like() && p.layout_mode != LayoutMode::None {
        add("display", "flex".into());
        add("flex-direction", if p.layout_mode == LayoutMode::Vertical { "column" } else { "row" }.into());
        if p.item_spacing != 0.0 {
            add("gap", px(p.item_spacing));
        }
        let pad = [p.padding_top, p.padding_right, p.padding_bottom, p.padding_left];
        if pad.iter().any(|v| *v != 0.0) {
            let v = if pad[0] == pad[2] && pad[1] == pad[3] {
                if pad[0] == pad[1] { px(pad[0]) } else { format!("{} {}", px(pad[0]), px(pad[1])) }
            } else {
                pad.iter().map(|v| px(*v)).collect::<Vec<_>>().join(" ")
            };
            add("padding", v);
        }
        add(
            "justify-content",
            match p.primary_axis_align_items {
                PrimaryAlign::Min => "flex-start",
                PrimaryAlign::Center => "center",
                PrimaryAlign::Max => "flex-end",
                PrimaryAlign::SpaceBetween => "space-between",
            }
            .into(),
        );
        add(
            "align-items",
            match p.counter_axis_align_items {
                CounterAlign::Min => "flex-start",
                CounterAlign::Center => "center",
                CounterAlign::Max => "flex-end",
            }
            .into(),
        );
    }
    if node.kind.is_frame_like() && p.clips_content && !node.children.is_empty() {
        add("overflow", "hidden".into());
    }

    // Background (or text color).
    let fills: Vec<&Paint> = p.fills.iter().filter(|f| f.is_visible()).collect();
    let is_text = node.kind == NodeKind::Text;
    let has_shape = !matches!(node.kind, NodeKind::Group | NodeKind::Page | NodeKind::Document);
    if is_text {
        match fills.last() {
            Some(Paint::Solid { color: c, opacity, .. }) => add("color", color(*c, *opacity)),
            Some(paint) => {
                if let Some(bg) = background_layer(doc, paint, w, h) {
                    add("background", bg);
                    add("-webkit-background-clip", "text".into());
                    add("background-clip", "text".into());
                    add("-webkit-text-fill-color", "transparent".into());
                }
            }
            None => {}
        }
    } else if has_shape && node.kind != NodeKind::Vector && !fills.is_empty() {
        let layers: Vec<String> = fills.iter().rev().filter_map(|f| background_layer(doc, f, w, h)).collect();
        if layers.len() == 1 && fills.len() == 1 && matches!(fills[0], Paint::Solid { .. }) {
            if let Paint::Solid { color: c, opacity, .. } = fills[0] {
                add("background", color(*c, *opacity));
            }
        } else if !layers.is_empty() {
            add("background", layers.join(", "));
        }
    }

    // Border.
    let stroke = p.strokes.iter().rev().find(|s| s.is_visible());
    if has_shape && !is_text && node.kind != NodeKind::Vector && p.stroke_weight > 0.0 {
        if let Some(s) = stroke {
            let style = if p.dash_pattern.iter().sum::<f64>() > 0.0 { "dashed" } else { "solid" };
            let value = format!("{} {style} {}", px(p.stroke_weight), color(s.primary_color(), s.opacity()));
            match p.stroke_align {
                StrokeAlign::Inside => add("border", value),
                StrokeAlign::Center => {
                    add("outline", value);
                    add("outline-offset", format!("-{}", px(p.stroke_weight / 2.0)));
                }
                StrokeAlign::Outside => add("outline", value),
            }
        }
    }

    // Radius.
    if matches!(node.kind, NodeKind::Ellipse) {
        add("border-radius", "50%".into());
    } else if node.kind.is_frame_like() || node.kind == NodeKind::Rectangle {
        let r = p.corner_radii();
        if r.iter().any(|v| *v > 0.0) {
            add("border-radius", if r.iter().all(|v| *v == r[0]) { px(r[0]) } else { r.iter().map(|v| px(*v)).collect::<Vec<_>>().join(" ") });
        }
    }

    // Effects.
    let mut shadows = Vec::new();
    for e in p.effects.iter().rev() {
        match e {
            Effect::DropShadow { color: c, offset, radius, spread, visible: true } => {
                if is_text {
                    shadows.push(format!("{} {} {} {}", px(offset.x), px(offset.y), px(*radius), color(*c, 1.0)));
                } else {
                    shadows.push(format!("{} {} {} {} {}", px(offset.x), px(offset.y), px(*radius), px(*spread), color(*c, 1.0)));
                }
            }
            Effect::InnerShadow { color: c, offset, radius, spread, visible: true } if !is_text => {
                shadows.push(format!("inset {} {} {} {} {}", px(offset.x), px(offset.y), px(*radius), px(*spread), color(*c, 1.0)));
            }
            _ => {}
        }
    }
    if !shadows.is_empty() {
        add(if is_text { "text-shadow" } else { "box-shadow" }, shadows.join(", "));
    }
    for e in &p.effects {
        match e {
            Effect::LayerBlur { radius, visible: true } => add("filter", format!("blur({})", px(*radius))),
            Effect::BackgroundBlur { radius, visible: true } => add("backdrop-filter", format!("blur({})", px(*radius))),
            _ => {}
        }
    }
    if p.opacity < 1.0 {
        add("opacity", n(p.opacity));
    }
    if let Some(b) = blend(p.blend_mode) {
        add("mix-blend-mode", b.into());
    }

    if is_text {
        text_declarations(p, &mut d);
    }
    d
}

fn text_declarations(p: &fg_model::Props, d: &mut Vec<(String, String)>) {
    let mut add = |k: &str, v: String| d.push((k.to_string(), v));
    add("font-family", format!("'{}', sans-serif", p.font_family.replace('\'', "")));
    add("font-size", px(p.font_size));
    add("font-weight", p.font_weight.to_string());
    if p.italic {
        add("font-style", "italic".into());
    }
    add("line-height", p.line_height.map_or("normal".into(), px));
    if p.letter_spacing != 0.0 {
        add("letter-spacing", px(p.letter_spacing));
    }
    add(
        "text-align",
        match p.text_align {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
        .into(),
    );
    match p.text_decoration {
        TextDecoration::Underline => add("text-decoration", "underline".into()),
        TextDecoration::Strikethrough => add("text-decoration", "line-through".into()),
        TextDecoration::None => {}
    }
    match p.text_case {
        TextCase::Upper => add("text-transform", "uppercase".into()),
        TextCase::Lower => add("text-transform", "lowercase".into()),
        TextCase::Title => add("text-transform", "capitalize".into()),
        _ => {}
    }
    if p.paragraph_indent != 0.0 {
        add("text-indent", px(p.paragraph_indent));
    }
    if p.text_auto_resize == TextAutoResize::WidthAndHeight {
        add("white-space", "nowrap".into());
    }
}

/// Declarations as CSS text, one per line.
pub fn css(doc: &Document, id: NodeId) -> String {
    let mut out = String::new();
    for (k, v) in declarations(doc, id) {
        let _ = writeln!(out, "{k}: {v};");
    }
    out
}

fn arbitrary(v: &str) -> String {
    v.replace(' ', "_").replace(", ", ",")
}

/// Tailwind classes for the same declarations (arbitrary values where there's
/// no utility).
pub fn tailwind(doc: &Document, id: NodeId) -> String {
    let mut classes: Vec<String> = Vec::new();
    for (k, v) in declarations(doc, id) {
        let a = arbitrary(&v);
        let class = match (k.as_str(), v.as_str()) {
            ("display", "flex") => "flex".into(),
            ("flex-direction", "column") => "flex-col".into(),
            ("flex-direction", "row") => "flex-row".into(),
            ("position", "absolute") => "absolute".into(),
            ("overflow", "hidden") => "overflow-hidden".into(),
            ("box-sizing", "border-box") => "box-border".into(),
            ("justify-content", "flex-start") => "justify-start".into(),
            ("justify-content", "flex-end") => "justify-end".into(),
            ("justify-content", "center") => "justify-center".into(),
            ("justify-content", "space-between") => "justify-between".into(),
            ("align-items", "flex-start") => "items-start".into(),
            ("align-items", "flex-end") => "items-end".into(),
            ("align-items", "center") => "items-center".into(),
            ("align-self", "stretch") => "self-stretch".into(),
            ("flex", "1 0 0") => "flex-[1_0_0]".into(),
            ("border-radius", "50%") => "rounded-full".into(),
            ("font-style", "italic") => "italic".into(),
            ("text-align", t) => format!("text-{t}"),
            ("text-transform", t) => t.to_string(),
            ("white-space", "nowrap") => "whitespace-nowrap".into(),
            ("width", _) => format!("w-[{a}]"),
            ("height", _) => format!("h-[{a}]"),
            ("left", _) => format!("left-[{a}]"),
            ("top", _) => format!("top-[{a}]"),
            ("gap", _) => format!("gap-[{a}]"),
            ("padding", _) => format!("p-[{a}]"),
            ("border-radius", _) => format!("rounded-[{a}]"),
            ("opacity", _) => format!("opacity-[{a}]"),
            ("background", _) => format!("bg-[{a}]"),
            ("color", _) => format!("text-[{a}]"),
            ("font-size", _) => format!("text-[{a}]"),
            ("font-weight", _) => format!("font-[{a}]"),
            ("line-height", "normal") => "leading-normal".into(),
            ("line-height", _) => format!("leading-[{a}]"),
            ("letter-spacing", _) => format!("tracking-[{a}]"),
            ("font-family", _) => format!("font-[{}]", arbitrary(&v.replace('\'', ""))),
            ("box-shadow", _) => format!("shadow-[{a}]"),
            _ => format!("[{k}:{a}]"),
        };
        classes.push(class);
    }
    classes.join(" ")
}
