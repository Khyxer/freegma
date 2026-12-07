//! Node serialization for agents: compact text outline and JSON.

use fg_model::{Document, Node, NodeId, NodeKind};
use serde_json::{Map, Value, json};
use std::fmt::Write as _;

const TEXT_KEYS: &[&str] = &[
    "characters",
    "font_family",
    "font_size",
    "font_weight",
    "italic",
    "line_height",
    "letter_spacing",
    "paragraph_spacing",
    "paragraph_indent",
    "text_decoration",
    "text_case",
    "text_style_ranges",
    "text_align",
    "text_auto_resize",
    "text_style_id",
];

/// Whether a property applies to a node of `kind`.
fn relevant(kind: NodeKind, key: &str) -> bool {
    match key {
        k if TEXT_KEYS.contains(&k) => kind == NodeKind::Text,
        "clips_content" | "layout_mode" | "item_spacing" | "padding_left" | "padding_right" | "padding_top" | "padding_bottom"
        | "primary_axis_align_items" | "counter_axis_align_items" => kind.is_frame_like(),
        "component_id" => kind == NodeKind::Instance,
        // Internal link to the mirrored node; not useful to agents.
        "component_source" => false,
        "layout_sizing_horizontal" | "layout_sizing_vertical" | "layout_positioning" => {
            !matches!(kind, NodeKind::Page | NodeKind::Document)
        }
        "corner_radius" | "top_left_radius" | "top_right_radius" | "bottom_right_radius" | "bottom_left_radius" => {
            kind.is_frame_like() || kind == NodeKind::Rectangle
        }
        "vector_paths" => kind == NodeKind::Vector,
        "boolean_operation" => kind == NodeKind::BooleanOperation,
        "is_mask" => !matches!(kind, NodeKind::Page | NodeKind::Document),
        "explicit_variable_modes" | "bound_variables" | "export_settings" => kind != NodeKind::Document,
        "guides" => kind == NodeKind::Page,
        "layout_wrap" | "counter_axis_spacing" | "counter_axis_align_content" | "layout_grids" => kind.is_frame_like(),
        "min_width" | "max_width" | "min_height" | "max_height" | "constraints" => !matches!(kind, NodeKind::Page | NodeKind::Document),
        "fills" | "strokes" | "fill_style_id" | "stroke_style_id" | "stroke_weight" | "stroke_align" | "stroke_cap" | "stroke_join" | "dash_pattern" => {
            !matches!(kind, NodeKind::Group | NodeKind::Page | NodeKind::Document)
        }
        "x" | "y" | "width" | "height" | "rotation" | "opacity" | "locked" | "effects" | "effect_style_id" | "blend_mode" => {
            !matches!(kind, NodeKind::Page | NodeKind::Document)
        }
        _ => true,
    }
}

/// Keeps only properties that apply to `kind`, preserving field order.
fn retain_relevant(kind: NodeKind, map: &mut Map<String, Value>) {
    *map = std::mem::take(map)
        .into_iter()
        .filter(|(k, v)| relevant(kind, k) && !(k == "overridden" && v.as_array().is_some_and(|a| a.is_empty())))
        .collect();
}

fn to_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Full JSON description of one node: every relevant property, children ids
/// and its bounds in page coordinates.
pub fn node_json(doc: &Document, n: &Node) -> Value {
    let mut props = to_map(serde_json::to_value(n.props.to_patch()).expect("serializable"));
    retain_relevant(n.kind, &mut props);
    let mut m = Map::new();
    m.insert("id".into(), n.id.to_string().into());
    m.insert("type".into(), n.kind.as_str().into());
    if let Some(p) = n.parent {
        m.insert("parent".into(), p.to_string().into());
    }
    m.extend(props);
    if n.kind.is_container() {
        m.insert("children".into(), n.children.iter().map(|c| Value::from(c.to_string())).collect());
    }
    if let Some(b) = doc.page_bounds(n.id) {
        m.insert("absolute_bounds".into(), json!({"x": b.x0, "y": b.y0, "width": b.width(), "height": b.height()}));
    }
    variant_info(doc, n, &mut m);
    if n.kind == NodeKind::Text && !fg_render::text::has_font(&n.props.font_family) {
        m.insert("missing_font".into(), true.into());
    }
    Value::Object(m)
}

/// Variant properties of components/instances and the options of sets.
fn variant_info(doc: &Document, n: &Node, m: &mut Map<String, Value>) {
    use crate::variants;
    let comp = match n.kind {
        NodeKind::Component => Some(n.id),
        NodeKind::Instance => n.props.component_id,
        NodeKind::ComponentSet => {
            m.insert("variant_options".into(), json!(variants::options(doc, n.id)));
            None
        }
        _ => None,
    };
    if n.kind == NodeKind::Instance {
        let values = crate::engine::instance_property_values(doc, n.id);
        if !values.is_empty() {
            m.insert("properties".into(), Value::Object(values));
        }
    }
    if let Some(c) = comp
        && let Some(set) = variants::set_of(doc, c)
    {
        if let Some(p) = doc.get(c).and_then(|c| variants::parse(&c.props.name)) {
            m.insert("variant_properties".into(), json!(p));
        }
        m.insert("variant_options".into(), json!(variants::options(doc, set)));
    }
}

/// Nested JSON tree with only non-default properties.
pub fn tree_json(doc: &Document, id: NodeId, depth: Option<u32>) -> Value {
    let n = &doc.get(id).expect("caller checked");
    let mut props = to_map(serde_json::to_value(n.props.diff(&n.kind.default_props())).expect("serializable"));
    retain_relevant(n.kind, &mut props);
    let mut m = Map::new();
    m.insert("id".into(), id.to_string().into());
    m.insert("type".into(), n.kind.as_str().into());
    m.insert("name".into(), n.props.name.clone().into());
    m.extend(props);
    if !n.children.is_empty() {
        if depth == Some(0) {
            m.insert("children_count".into(), n.children.len().into());
        } else {
            let d = depth.map(|d| d - 1);
            m.insert("children".into(), n.children.iter().map(|c| tree_json(doc, *c, d)).collect());
        }
    }
    Value::Object(m)
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}").trim_end_matches('0').to_string() }
}

fn compact(v: &Value) -> String {
    match v {
        Value::String(s) if !s.contains(' ') && !s.is_empty() => s.clone(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), fmt_num),
        Value::Array(items) => format!("[{}]", items.iter().map(compact).collect::<Vec<_>>().join(",")),
        Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("SOLID") && o.len() == 2 => {
            compact(&o["color"])
        }
        Value::Object(o) => compact_typed(o).unwrap_or_else(|| v.to_string()),
        other => other.to_string(),
    }
}

/// `GRADIENT_LINEAR(#F00@0,#00F@1)`, `DROP_SHADOW(#00000040 0,4 r=4)`, `LAYER_BLUR(r=8)`.
fn compact_typed(o: &Map<String, Value>) -> Option<String> {
    let ty = o.get("type")?.as_str()?;
    let num = |k: &str| o.get(k).and_then(Value::as_f64);
    let mut parts: Vec<String> = Vec::new();
    if let Some(stops) = o.get("gradient_stops").and_then(Value::as_array) {
        let s: Vec<String> = stops
            .iter()
            .map(|s| format!("{}@{}", s["color"].as_str().unwrap_or("?"), fmt_num(s["position"].as_f64().unwrap_or(0.0))))
            .collect();
        parts.push(s.join(","));
        if let Some(t) = o.get("gradient_transform") {
            parts.push(format!("transform={}", compact(t)));
        }
    } else if ty.ends_with("SHADOW") {
        let off = o.get("offset")?;
        parts.push(format!(
            "{} {},{}",
            o.get("color")?.as_str()?,
            fmt_num(off["x"].as_f64()?),
            fmt_num(off["y"].as_f64()?)
        ));
    }
    if let Some(h) = o.get("image_hash").and_then(Value::as_str) {
        parts.push(h.to_string());
        parts.push(o.get("scale_mode").and_then(Value::as_str).unwrap_or("FILL").to_string());
        if let Some(t) = o.get("image_transform") {
            parts.push(format!("transform={}", compact(t)));
        }
        if let Some(f) = num("scaling_factor") {
            parts.push(format!("scaling_factor={}", fmt_num(f)));
        }
    }
    if let Some(r) = num("radius") {
        parts.push(format!("r={}", fmt_num(r)));
    }
    if let Some(sp) = num("spread") {
        parts.push(format!("spread={}", fmt_num(sp)));
    }
    if ty == "SOLID" {
        parts.push(o.get("color")?.as_str()?.to_string());
    }
    if let Some(op) = num("opacity") {
        parts.push(format!("opacity={}", fmt_num(op)));
    }
    if o.get("visible") == Some(&Value::Bool(false)) {
        parts.push("hidden".into());
    }
    Some(format!("{ty}({})", parts.join(" ")))
}

/// `0-5 font_weight=700; 6-11 fills=[#FF0000]` (start-end, then the overrides).
fn compact_ranges(v: &Value) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(|r| {
            let mut s = format!("{}-{}", r.get("start").map_or_else(String::new, compact), r.get("end").map_or_else(String::new, compact));
            for (k, v) in r.iter().filter(|(k, _)| *k != "start" && *k != "end") {
                let _ = write!(s, " {k}={}", compact(v));
            }
            s
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Compact outline: `TYPE id "name" x,y w×h key=value...`, children indented.
/// Only non-default properties are listed.
pub fn tree_text(doc: &Document, id: NodeId, depth: Option<u32>) -> String {
    let mut out = String::new();
    write_line(doc, id, 0, depth, &mut out);
    out
}

/// `id "name"` of an asset (style, variable, collection) for the outline.
fn asset_label(doc: &Document, id: NodeId) -> String {
    match doc.asset(id) {
        Some(a) => format!("{id}({})", a.name()),
        None => id.to_string(),
    }
}

/// Outline form of properties that point at assets or are lists of guides:
/// ids with names, so agents don't need a lookup.
fn with_asset_names(doc: &Document, n: &Node, key: &str) -> Option<String> {
    let p = &n.props;
    match key {
        "fill_style_id" => p.fill_style_id.map(|id| asset_label(doc, id)),
        "stroke_style_id" => p.stroke_style_id.map(|id| asset_label(doc, id)),
        "effect_style_id" => p.effect_style_id.map(|id| asset_label(doc, id)),
        "text_style_id" => p.text_style_id.map(|id| asset_label(doc, id)),
        "bound_variables" => {
            let s: Vec<String> = p.bound_variables.iter().map(|(f, v)| format!("{f}:{}", asset_label(doc, *v))).collect();
            Some(format!("{{{}}}", s.join(", ")))
        }
        "explicit_variable_modes" => {
            let s: Vec<String> = p
                .explicit_variable_modes
                .iter()
                .map(|(c, m)| {
                    let coll = c.parse::<NodeId>().ok().and_then(|c| doc.asset(c));
                    let mode = match coll {
                        Some(fg_model::Asset::VariableCollection(vc)) => vc.mode(m).map_or(m.clone(), |md| format!("{m}({})", md.name)),
                        _ => m.clone(),
                    };
                    let cname = coll.map_or(c.clone(), |a| format!("{c}({})", a.name()));
                    format!("{cname}:{mode}")
                })
                .collect();
            Some(format!("{{{}}}", s.join(", ")))
        }
        "guides" => {
            let s: Vec<String> = p.guides.iter().map(|g| format!("{:?}{}", g.axis, fmt_num(g.offset))).collect();
            Some(format!("[{}]", s.join(",")))
        }
        _ => None,
    }
}

fn write_line(doc: &Document, id: NodeId, indent: usize, depth: Option<u32>, out: &mut String) {
    let Some(n) = doc.get(id) else { return };
    let p = &n.props;
    let _ = write!(out, "{}{} {} {:?}", "  ".repeat(indent), n.kind, id, p.name);
    if !matches!(n.kind, NodeKind::Page | NodeKind::Document) {
        let _ = write!(out, " {},{} {}x{}", fmt_num(p.x), fmt_num(p.y), fmt_num(p.width), fmt_num(p.height));
    }
    // Inside instances, list only what differs from the main component.
    let base = p
        .component_id
        .filter(|_| n.kind == NodeKind::Instance)
        .or(p.component_source)
        .and_then(|src| doc.get(src))
        .map(|src| {
            let mut b = src.props.clone();
            b.component_id = p.component_id;
            b.component_source = p.component_source;
            b
        })
        .unwrap_or_else(|| n.kind.default_props());
    let mut diff = to_map(serde_json::to_value(p.diff(&base)).expect("serializable"));
    if n.kind == NodeKind::Instance {
        diff.insert("component_id".into(), p.component_id.map_or(Value::Null, |c| c.to_string().into()));
    }
    retain_relevant(n.kind, &mut diff);
    if diff.contains_key("visible") {
        out.push_str(" hidden");
    }
    if n.kind == NodeKind::Text && !fg_render::text::has_font(&p.font_family) {
        out.push_str(" missing_font");
    }
    // Variants: which one an instance uses, and what a set offers.
    match n.kind {
        NodeKind::Instance => {
            if let Some(c) = p.component_id
                && crate::variants::set_of(doc, c).is_some()
                && let Some(v) = doc.get(c).map(|c| c.props.name.clone())
            {
                let _ = write!(out, " variant={{{v}}}");
            }
            let values = crate::engine::instance_property_values(doc, id);
            if !values.is_empty() {
                let s: Vec<String> = values.iter().map(|(k, v)| format!("{k}={v}")).collect();
                let _ = write!(out, " props={{{}}}", s.join(", "));
            }
        }
        NodeKind::ComponentSet => {
            let opts = crate::variants::options(doc, id);
            let s: Vec<String> = opts.iter().map(|(k, v)| format!("{k}:[{}]", v.join(","))).collect();
            let _ = write!(out, " options={{{}}}", s.join("; "));
        }
        _ => {}
    }
    for (k, v) in diff.iter().filter(|(k, _)| !["name", "x", "y", "width", "height", "visible"].contains(&k.as_str())) {
        if k == "text_style_ranges" {
            let _ = write!(out, " {k}=[{}]", compact_ranges(v));
            continue;
        }
        if let Some(s) = with_asset_names(doc, n, k) {
            let _ = write!(out, " {k}={s}");
            continue;
        }
        let _ = write!(out, " {k}={}", compact(v));
    }
    out.push('\n');
    if n.children.is_empty() {
        return;
    }
    if depth == Some(0) {
        let _ = writeln!(out, "{}… {} children", "  ".repeat(indent + 1), n.children.len());
        return;
    }
    // Top-most layer first, like the layers panel.
    for c in n.children.iter().rev() {
        write_line(doc, *c, indent + 1, depth.map(|d| d - 1), out);
    }
}

/// A node subtree as a `create_nodes` spec (type, non-default properties,
/// children), e.g. for copy/paste.
pub fn node_spec(doc: &Document, id: NodeId) -> Option<Value> {
    let n = doc.get(id)?;
    let mut props = to_map(serde_json::to_value(n.props.diff(&n.kind.default_props())).expect("serializable"));
    retain_relevant(n.kind, &mut props);
    let mut m = Map::new();
    m.insert("type".into(), n.kind.as_str().into());
    m.extend(props);
    if !n.children.is_empty() {
        m.insert("children".into(), n.children.iter().filter_map(|c| node_spec(doc, *c)).collect());
    }
    Some(Value::Object(m))
}
