//! Styles and variables in the UI: style pickers in the Fill/Stroke/Effects/
//! Text sections, local styles and page modes when nothing is selected, the
//! variables table, and the variable modes of frames. Everything goes
//! through the same commands agents use (set_styles, set_variables…).

use crate::editor::{Editor, fmt};
use crate::style_panel::swatch;
use crate::theme::*;
use crate::tools::{ICON_DETACH, ICON_STYLES, ICON_VARIABLE};
use crate::widgets::*;
use fg_model::assets::{Asset, VariableCollection};
use fg_model::{Node, NodeId, NodeKind, Paint, VariableType};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px, rgb, svg};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where a style applies on a layer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Slot {
    Fill,
    Stroke,
    Effect,
    Text,
}

impl Slot {
    pub(crate) fn prop(self) -> &'static str {
        match self {
            Slot::Fill => "fill_style_id",
            Slot::Stroke => "stroke_style_id",
            Slot::Effect => "effect_style_id",
            Slot::Text => "text_style_id",
        }
    }

    fn style_type(self) -> &'static str {
        match self {
            Slot::Fill | Slot::Stroke => "PAINT",
            Slot::Effect => "EFFECT",
            Slot::Text => "TEXT",
        }
    }

    fn accepts(self, a: &Asset) -> bool {
        matches!(
            (self, a),
            (Slot::Fill | Slot::Stroke, Asset::PaintStyle(_)) | (Slot::Effect, Asset::EffectStyle(_)) | (Slot::Text, Asset::TextStyle(_))
        )
    }

    fn current(self, n: &Node) -> Option<NodeId> {
        match self {
            Slot::Fill => n.props.fill_style_id,
            Slot::Stroke => n.props.stroke_style_id,
            Slot::Effect => n.props.effect_style_id,
            Slot::Text => n.props.text_style_id,
        }
    }

    /// The paint list a variable can be bound into ("fills.0").
    fn paint_list(self) -> Option<&'static str> {
        match self {
            Slot::Fill => Some("fills"),
            Slot::Stroke => Some("strokes"),
            _ => None,
        }
    }
}

/// Small icon used as a dropdown trigger.
fn icon_trigger(icon: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(3.))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(svg().size(px(14.)).data(icon.as_bytes()).text_color(rgb(TEXT_MUTED)))
}

/// A pill naming the variable a value comes from.
fn variable_pill(name: &str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .px(px(6.))
        .rounded(px(3.))
        .bg(rgb(BG_FIELD))
        .border_1()
        .border_color(rgb(BORDER))
        .min_w_0()
        .child(svg().flex_none().size(px(12.)).data(ICON_VARIABLE.as_bytes()).text_color(rgb(TEXT_MUTED)))
        .child(div().text_color(rgb(TEXT)).overflow_hidden().whitespace_nowrap().child(name.to_string()))
}

fn type_label(t: VariableType) -> &'static str {
    match t {
        VariableType::Color => "Color",
        VariableType::Float => "Number",
        VariableType::String => "String",
        VariableType::Boolean => "Boolean",
    }
}

/// A key unique to one user gesture, so a multi-command change is one undo step.
fn gesture_key(what: &str) -> String {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format!("{what}-{t}")
}

/// Text shown for a variable value in the table.
fn value_text(doc: &fg_model::Document, v: &Value) -> String {
    if let Some(a) = fg_model::assets::alias_of(v) {
        return format!("={}", doc.asset(a).map_or("?", |a| a.name()));
    }
    match v {
        Value::String(s) => s.trim_start_matches('#').to_string(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), fmt),
        other => other.to_string(),
    }
}

/// Properties of `n` a variable can drive, with the variable type they take.
fn bindable_fields(n: &Node) -> Vec<(&'static str, VariableType)> {
    use VariableType::*;
    let mut v = vec![("width", Float), ("height", Float), ("opacity", Float), ("visible", Boolean), ("fills.0", Color)];
    if !matches!(n.kind, NodeKind::Group) {
        v.extend([("strokes.0", Color), ("stroke_weight", Float)]);
    }
    if n.kind.is_frame_like() || n.kind == NodeKind::Rectangle {
        v.push(("corner_radius", Float));
    }
    if n.kind.is_frame_like() && n.props.layout_mode != fg_model::LayoutMode::None {
        v.extend([("item_spacing", Float), ("padding_left", Float), ("padding_right", Float), ("padding_top", Float), ("padding_bottom", Float), ("counter_axis_spacing", Float)]);
    }
    if n.kind == NodeKind::Text {
        v.extend([("characters", String), ("font_family", String), ("font_size", Float), ("font_weight", Float), ("letter_spacing", Float), ("line_height", Float), ("paragraph_spacing", Float)]);
    }
    v.retain(|(k, _)| !n.props.bound_variables.contains_key(*k));
    v
}

fn field_label(key: &str) -> String {
    match key {
        "fills.0" => "Fill".into(),
        "strokes.0" => "Stroke".into(),
        "characters" => "Text".into(),
        k => {
            let s = k.replace('_', " ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

impl Editor {
    fn assets_list(&self) -> Vec<(NodeId, Asset)> {
        self.engine.borrow().document().assets().into_iter().map(|(id, a)| (id, a.clone())).collect()
    }

    fn asset_name(&self, id: NodeId) -> Option<String> {
        self.engine.borrow().document().asset(id).map(|a| a.name().to_string())
    }

    /// Styles button of a section: apply a style (or bind a color variable),
    /// or create a style from the layer's current values.
    pub(crate) fn style_picker(&mut self, slot: Slot, n: &Node, cx: &mut Context<Self>) -> gpui::Div {
        let id = n.id;
        let assets = self.assets_list();
        let styles: Vec<(NodeId, String)> = assets.iter().filter(|(_, a)| slot.accepts(a)).map(|(i, a)| (*i, a.name().to_string())).collect();
        let vars: Vec<(NodeId, String)> = if slot.paint_list().is_some() {
            assets.iter().filter(|(_, a)| matches!(a, Asset::Variable(v) if v.resolved_type == VariableType::Color)).map(|(i, a)| (*i, a.name().to_string())).collect()
        } else {
            vec![]
        };
        let current = slot.current(n);
        let mut options: Vec<SharedString> = styles.iter().map(|(_, name)| SharedString::from(name.clone())).collect();
        options.extend(vars.iter().map(|(_, name)| SharedString::from(format!("Variable: {name}"))));
        let create = current.is_none();
        if create {
            options.push("Create style from this".into());
        }
        let selected = current.and_then(|c| styles.iter().position(|(i, _)| *i == c));
        let n = n.clone();
        self.dropdown(&format!("styles-{}", slot.prop()), icon_trigger(ICON_STYLES), options, selected, move |this, i, cx| {
            if let Some((sid, _)) = styles.get(i) {
                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), slot.prop(): sid.to_string()}]}), cx);
            } else if let Some((vid, _)) = vars.get(i - styles.len()) {
                this.bind_paint_variable(&n, slot, *vid, cx);
            } else {
                this.create_style_from(&n, slot, cx);
            }
        }, cx)
    }

    /// Binds a color variable to the first paint of a fill/stroke list.
    fn bind_paint_variable(&mut self, n: &Node, slot: Slot, var: NodeId, cx: &mut Context<Self>) {
        let Some(list) = slot.paint_list() else { return };
        let id = n.id.to_string();
        let mut commands = vec![];
        let empty = if list == "fills" { n.props.fills.is_empty() } else { n.props.strokes.is_empty() };
        if empty || slot.current(n).is_some() {
            // A style would overwrite the paint: detach it (keeping its paints).
            let mut u = json!({"id": id, slot.prop(): null});
            if empty {
                u[list] = json!(["#000000"]);
            }
            commands.push(json!({"command": "update_nodes", "updates": [u]}));
        }
        commands.push(json!({"command": "bind_variable", "ids": [id], "field": format!("{list}.0"), "variable": var.to_string()}));
        self.run(json!({"command": "batch", "label": "Bind variable", "commands": commands}), cx);
    }

    /// New style with the layer's values, applied to it (one undo step).
    fn create_style_from(&mut self, n: &Node, slot: Slot, cx: &mut Context<Self>) {
        let count = self.assets_list().iter().filter(|(_, a)| slot.accepts(a)).count() + 1;
        let p = &n.props;
        let mut spec = json!({"type": slot.style_type()});
        let name = match slot {
            Slot::Fill | Slot::Stroke => {
                let paints = if slot == Slot::Fill { &p.fills } else { &p.strokes };
                spec["paints"] = json!(paints);
                match paints.first() {
                    Some(Paint::Solid { color, .. }) if paints.len() == 1 => color.with_alpha(1.0).to_string(),
                    _ => format!("Paint {count}"),
                }
            }
            Slot::Effect => {
                spec["from_node"] = n.id.to_string().into();
                format!("Effect {count}")
            }
            Slot::Text => {
                spec["from_node"] = n.id.to_string().into();
                format!("{} {}/{}", p.font_family, fmt(p.font_size), crate::font_picker::weight_name(p.font_weight))
            }
        };
        spec["name"] = name.into();
        let key = gesture_key("create-style");
        let Some(r) = self.run_merged(json!({"command": "set_styles", "styles": [spec]}), Some(&key), cx) else { return };
        let Some(sid) = r["ids"][0].as_str().map(String::from) else { return };
        self.run_merged(json!({"command": "update_nodes", "updates": [{"id": n.id.to_string(), slot.prop(): sid}]}), Some(&key), cx);
        self.set_status("Style created: rename it in its field".into());
    }

    /// The style applied to a section (name editable, detach button), if any.
    pub(crate) fn applied_style_row(&mut self, slot: Slot, n: &Node, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let sid = slot.current(n)?;
        let asset = self.engine.borrow().document().asset(sid).cloned()?;
        let chip: AnyElement = match &asset {
            Asset::PaintStyle(s) => match s.paints.first() {
                Some(p) => swatch(p, 16.).into_any_element(),
                None => div().size(px(16.)).into_any_element(),
            },
            Asset::TextStyle(_) => div().w(px(16.)).flex_none().text_color(rgb(TEXT_MUTED)).child("Ag").into_any_element(),
            _ => svg().flex_none().size(px(14.)).data(ICON_STYLES.as_bytes()).text_color(rgb(TEXT_MUTED)).into_any_element(),
        };
        let name = self.field(&format!("style:{sid}:name"), asset.name().to_string(), window, cx);
        let id = n.id;
        let detach = svg_button(format!("detach-{}", slot.prop()), ICON_DETACH)
            .tooltip(|_, cx| cx.new(|_| Tooltip("Detach style".into())).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), slot.prop(): null}]}), cx);
            }));
        Some(div().flex().items_center().gap(px(6.)).child(chip).child(div().flex_1().min_w_0().child(name)).child(detach))
    }

    /// The variable bound to paint `i` of `list`, shown instead of its color.
    pub(crate) fn bound_paint_pill(&mut self, n: &Node, list: &'static str, i: usize, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let var = *n.props.bound_variables.get(&format!("{list}.{i}"))?;
        let name = self.asset_name(var).unwrap_or_else(|| "?".into());
        let id = n.id;
        let detach = svg_button(format!("unbind-{list}-{i}"), ICON_DETACH)
            .tooltip(|_, cx| cx.new(|_| Tooltip("Detach variable".into())).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run(json!({"command": "bind_variable", "ids": [id.to_string()], "field": format!("{list}.{i}"), "variable": null}), cx);
            }));
        Some(div().flex().items_center().gap(px(4.)).min_w_0().child(variable_pill(&name).flex_1()).child(detach))
    }

    /// Mode per collection for a frame or page ("Auto" = inherited).
    pub(crate) fn modes_section(&mut self, n: &Node, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let colls: Vec<(NodeId, VariableCollection)> = self
            .assets_list()
            .into_iter()
            .filter_map(|(id, a)| match a {
                Asset::VariableCollection(c) if c.modes.len() > 1 => Some((id, c)),
                _ => None,
            })
            .collect();
        if colls.is_empty() {
            return None;
        }
        let mut s = section().child(header("Variable modes"));
        for (cid, c) in colls {
            let current = n.props.explicit_variable_modes.get(&cid.to_string()).and_then(|m| c.mode(m)).map(|m| m.mode_id.clone());
            let mut options: Vec<SharedString> = vec!["Auto".into()];
            options.extend(c.modes.iter().map(|m| SharedString::from(m.name.clone())));
            let selected = match &current {
                Some(m) => c.modes.iter().position(|x| x.mode_id == *m).map(|i| i + 1),
                None => Some(0),
            };
            let label = selected.and_then(|i| options.get(i).cloned()).unwrap_or_else(|| "Auto".into());
            let trigger = div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(3.))
                .bg(rgb(BG_FIELD))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .child(div().text_color(rgb(TEXT)).child(label))
                .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
            let id = n.id;
            let modes = n.props.explicit_variable_modes.clone();
            let mode_ids: Vec<String> = c.modes.iter().map(|m| m.mode_id.clone()).collect();
            let dd = self.dropdown(&format!("mode-{cid}"), trigger, options, selected, move |this, i, cx| {
                let mut m = modes.clone();
                match i.checked_sub(1).and_then(|i| mode_ids.get(i)) {
                    Some(mode) => m.insert(cid.to_string(), mode.clone()),
                    None => m.remove(&cid.to_string()),
                };
                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "explicit_variable_modes": m}]}), cx);
            }, cx);
            s = s.child(div().flex().items_center().gap(px(8.)).child(div().w(px(72.)).flex_none().text_color(rgb(TEXT_MUTED)).overflow_hidden().child(c.name.clone())).child(dd.flex_1()));
        }
        Some(s)
    }

    /// Local styles and variables, shown when nothing is selected.
    pub(crate) fn local_assets_sections(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let assets = self.assets_list();
        let vars = assets.iter().filter(|(_, a)| matches!(a, Asset::Variable(_))).count();
        let colls = assets.iter().filter(|(_, a)| matches!(a, Asset::VariableCollection(_))).count();
        let open = div()
            .id("open-variables")
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(6.))
            .rounded(px(3.))
            .bg(rgb(BG_FIELD))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(svg().size(px(14.)).data(ICON_VARIABLE.as_bytes()).text_color(rgb(TEXT_MUTED)))
            .child(div().text_color(rgb(TEXT)).child("Open variables"))
            .child(div().flex_1())
            .child(div().text_color(rgb(TEXT_MUTED)).child(format!("{vars} in {colls}")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.variables_open = true;
                cx.notify();
            }));
        let mut out = vec![section().child(header("Local variables")).child(open)];
        for (title, slot) in [("Color styles", Slot::Fill), ("Text styles", Slot::Text), ("Effect styles", Slot::Effect)] {
            let list: Vec<&(NodeId, Asset)> = assets.iter().filter(|(_, a)| slot.accepts(a)).collect();
            if list.is_empty() {
                continue;
            }
            let mut s = section().child(header(title));
            for (sid, a) in list {
                let sid = *sid;
                let name = self.field(&format!("style:{sid}:name"), a.name().to_string(), window, cx);
                let mut row = div().flex().items_center().gap(px(6.));
                match a {
                    Asset::PaintStyle(ps) => {
                        row = row.child(match ps.paints.first() {
                            Some(p) => swatch(p, 16.),
                            None => div().size(px(16.)).flex_none(),
                        });
                        row = row.child(div().flex_1().min_w_0().child(name));
                        if let [Paint::Solid { color, .. }] = ps.paints.as_slice() {
                            let hex = self.field(&format!("style:{sid}:hex"), color.to_string().trim_start_matches('#').to_string(), window, cx);
                            row = row.child(div().w(px(76.)).flex_none().child(hex));
                        }
                    }
                    Asset::TextStyle(ts) => {
                        let size = self.field(&format!("style:{sid}:size"), fmt(ts.font_size), window, cx);
                        row = row
                            .child(self.style_edit_toggle(sid, div().text_color(rgb(TEXT_MUTED)).child("Ag"), cx))
                            .child(div().flex_1().min_w_0().child(name))
                            .child(div().w(px(44.)).flex_none().child(size));
                    }
                    _ => {
                        row = row
                            .child(self.style_edit_toggle(sid, svg().size(px(14.)).data(ICON_STYLES.as_bytes()).text_color(rgb(TEXT_MUTED)).into_any_element(), cx))
                            .child(div().flex_1().min_w_0().child(name));
                    }
                }
                let remove = icon_button(format!("rm-style-{sid}"), "−")
                    .tooltip(|_, cx| cx.new(|_| Tooltip("Delete style (layers keep their values)".into())).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run(json!({"command": "delete_assets", "ids": [sid.to_string()]}), cx);
                    }));
                s = s.child(row.child(remove));
                if self.editing_style == Some(sid) {
                    s = s.child(self.style_details(sid, a, window, cx));
                }
            }
            out.push(s);
        }
        out
    }

    /// Icon of a style row: click to expand or collapse its editor.
    fn style_edit_toggle(&mut self, sid: NodeId, icon: impl IntoElement, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let open = self.editing_style == Some(sid);
        div()
            .id(SharedString::from(format!("edit-style-{sid}")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(3.))
            .when(open, |d| d.bg(rgb(BG_SELECTED)))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(icon)
            .tooltip(|_, cx| cx.new(|_| Tooltip("Edit style".into())).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.editing_style = if this.editing_style == Some(sid) { None } else { Some(sid) };
                cx.notify();
            }))
    }

    /// Every value of a text or effect style, editable.
    fn style_details(&mut self, sid: NodeId, a: &Asset, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let mut d = div().flex().flex_col().gap(px(6.)).pl(px(26.)).pb(px(4.));
        let set = move |this: &mut Editor, v: Value, cx: &mut Context<Editor>| {
            let mut v = v;
            v["id"] = sid.to_string().into();
            this.run(json!({"command": "set_styles", "styles": [v]}), cx);
        };
        match a {
            Asset::TextStyle(ts) => {
                let f = |this: &mut Editor, k: &str, v: String, window: &mut Window, cx: &mut Context<Editor>| this.field(&format!("style:{sid}:t:{k}"), v, window, cx);
                let family = f(self, "font_family", ts.font_family.clone(), window, cx);
                let weight = f(self, "font_weight", ts.font_weight.to_string(), window, cx);
                let lh = f(self, "line_height", ts.line_height.map_or_else(|| "Auto".into(), fmt), window, cx);
                let ls = f(self, "letter_spacing", fmt(ts.letter_spacing), window, cx);
                let ps = f(self, "paragraph_spacing", fmt(ts.paragraph_spacing), window, cx);
                let pi = f(self, "paragraph_indent", fmt(ts.paragraph_indent), window, cx);
                d = d
                    .child(labeled_auto("Font", family))
                    .child(row2(labeled_auto("Weight", weight), labeled_auto("Line", lh)))
                    .child(row2(labeled_auto("Letter", ls), labeled_auto("¶", ps)))
                    .child(row2(labeled_auto("⇥", pi), div().flex_1()));
                let italic = ts.italic;
                let mut flags = div().flex().gap(px(2.)).child(toggle(format!("st-i-{sid}"), "Italic", italic).on_click(cx.listener(move |this, _, _, cx| set(this, json!({"italic": !italic}), cx))));
                for (label, value, on) in [
                    ("U", "UNDERLINE", ts.text_decoration == fg_model::TextDecoration::Underline),
                    ("S", "STRIKETHROUGH", ts.text_decoration == fg_model::TextDecoration::Strikethrough),
                ] {
                    flags = flags.child(toggle(format!("st-d-{value}-{sid}"), label, on).on_click(cx.listener(move |this, _, _, cx| {
                        set(this, json!({"text_decoration": if on { "NONE" } else { value }}), cx)
                    })));
                }
                d = d.child(flags);
                let mut case = div().flex().gap(px(2.));
                for (label, value, c) in [("Aa", "ORIGINAL", fg_model::TextCase::Original), ("AA", "UPPER", fg_model::TextCase::Upper), ("aa", "LOWER", fg_model::TextCase::Lower), ("Ab", "TITLE", fg_model::TextCase::Title)] {
                    case = case.child(toggle(format!("st-c-{value}-{sid}"), label, ts.text_case == c).on_click(cx.listener(move |this, _, _, cx| set(this, json!({"text_case": value}), cx))));
                }
                d = d.child(case);
            }
            Asset::EffectStyle(es) => {
                let effects = serde_json::to_value(&es.effects).unwrap_or_default();
                for (i, e) in effects.as_array().cloned().unwrap_or_default().iter().enumerate() {
                    let ty = e["type"].as_str().unwrap_or_default().to_string();
                    let label = match ty.as_str() {
                        "DROP_SHADOW" => "Drop shadow",
                        "INNER_SHADOW" => "Inner shadow",
                        "LAYER_BLUR" => "Layer blur",
                        "BACKGROUND_BLUR" => "Background blur",
                        _ => "Effect",
                    };
                    let remove = icon_button(format!("st-e-rm-{sid}-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_style_effects(sid, |list| {
                            if i < list.len() {
                                list.remove(i);
                            }
                        }, cx)
                    }));
                    d = d.child(div().flex().items_center().justify_between().child(div().text_color(rgb(TEXT)).child(label)).child(remove));
                    let mut f = |k: &str, v: String| self.field(&format!("style:{sid}:e:{i}:{k}"), v, window, cx);
                    let blur = f("radius", fmt(e["radius"].as_f64().unwrap_or(0.0)));
                    if ty.ends_with("SHADOW") {
                        let x = f("x", fmt(e["offset"]["x"].as_f64().unwrap_or(0.0)));
                        let y = f("y", fmt(e["offset"]["y"].as_f64().unwrap_or(0.0)));
                        let spread = f("spread", fmt(e["spread"].as_f64().unwrap_or(0.0)));
                        let color = f("color", e["color"].as_str().unwrap_or("#00000040").trim_start_matches('#').to_string());
                        d = d
                            .child(row2(labeled("X", x), labeled("Y", y)))
                            .child(row2(labeled_auto("Blur", blur), labeled_auto("Spread", spread)))
                            .child(labeled_auto("Color", color));
                    } else {
                        d = d.child(row2(labeled_auto("Blur", blur), div().flex_1()));
                    }
                }
                let add = toggle(format!("st-e-add-{sid}"), "+ Drop shadow", false).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_style_effects(sid, |list| list.push(json!({"type": "DROP_SHADOW"})), cx)
                }));
                d = d.child(div().flex().child(add));
            }
            _ => {}
        }
        d
    }

    /// Changes an effect style's effect list (as JSON) and saves it.
    fn edit_style_effects(&mut self, sid: NodeId, f: impl FnOnce(&mut Vec<Value>), cx: &mut Context<Self>) {
        let Some(Asset::EffectStyle(es)) = self.engine.borrow().document().asset(sid).cloned() else { return };
        let mut list: Vec<Value> = serde_json::to_value(&es.effects).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        f(&mut list);
        self.run(json!({"command": "set_styles", "styles": [{"id": sid.to_string(), "effects": list}]}), cx);
    }

    /// "style:<id>:t:<prop>" and "style:<id>:e:<index>:<prop>" fields.
    fn apply_style_value(&mut self, sid: &str, parts: &[&str], value: &str, cx: &mut Context<Self>) {
        let v = value.trim();
        let num = v.replace(',', ".").parse::<f64>();
        match parts {
            ["t", prop] => {
                let val = match (*prop, num) {
                    ("font_family", _) if !v.is_empty() => json!(v),
                    ("font_weight", Ok(w)) if (1.0..=1000.0).contains(&w) => json!(w.round() as u64),
                    ("line_height", _) if v.is_empty() || v.eq_ignore_ascii_case("auto") => Value::Null,
                    ("line_height", Ok(n)) if n > 0.0 => json!(n),
                    ("paragraph_spacing", Ok(n)) if n >= 0.0 => json!(n),
                    ("letter_spacing" | "paragraph_indent", Ok(n)) => json!(n),
                    _ => return self.set_status(format!("'{value}' is not a valid {}", prop.replace('_', " "))),
                };
                let mut style = json!({"id": sid});
                style[*prop] = val;
                self.run(json!({"command": "set_styles", "styles": [style]}), cx);
            }
            ["e", i, prop] => {
                let Ok(i) = i.parse::<usize>() else { return };
                let Ok(id) = sid.parse::<NodeId>() else { return };
                let val = match (*prop, num) {
                    ("color", _) => match format!("#{}", v.trim_start_matches('#')).parse::<fg_model::Color>() {
                        Ok(c) => json!(c.to_string()),
                        Err(_) => return self.set_status(format!("'{value}' is not a hex color")),
                    },
                    ("radius", Ok(n)) if n >= 0.0 => json!(n),
                    ("x" | "y" | "spread", Ok(n)) => json!(n),
                    _ => return self.set_status(format!("'{value}' is not a number")),
                };
                self.edit_style_effects(id, |list| {
                    let Some(e) = list.get_mut(i) else { return };
                    match *prop {
                        "x" | "y" => {
                            if !e["offset"].is_object() {
                                e["offset"] = json!({"x": 0, "y": 4});
                            }
                            e["offset"][*prop] = val;
                        }
                        p => e[p] = val,
                    }
                }, cx);
            }
            _ => {}
        }
    }

    /// Commits a field of a style, variable, collection or mode.
    pub(crate) fn apply_asset_field(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        let parts: Vec<&str> = key.split(':').collect();
        if parts.first() == Some(&"style") && parts.len() > 4 {
            let sid = format!("{}:{}", parts[1], parts[2]);
            return self.apply_style_value(&sid, &parts[3..], value, cx);
        }
        // Ids contain a colon ("1:5"): rebuild them from two parts.
        let id = |i: usize| format!("{}:{}", parts.get(i).copied().unwrap_or_default(), parts.get(i + 1).copied().unwrap_or_default());
        let cmd = match parts.first().copied() {
            Some("style") => {
                let sid = id(1);
                match parts.get(3).copied() {
                    Some("name") if !value.is_empty() => json!({"command": "set_styles", "styles": [{"id": sid, "name": value}]}),
                    Some("hex") => match format!("#{}", value.trim_start_matches('#')).parse::<fg_model::Color>() {
                        Ok(c) => json!({"command": "set_styles", "styles": [{"id": sid, "paints": [c.to_string()]}]}),
                        Err(_) => return self.set_status(format!("'{value}' is not a hex color")),
                    },
                    Some("size") => match value.replace(',', ".").parse::<f64>() {
                        Ok(v) if v > 0.0 => json!({"command": "set_styles", "styles": [{"id": sid, "font_size": v}]}),
                        _ => return self.set_status(format!("'{value}' is not a font size")),
                    },
                    _ => return,
                }
            }
            Some("coll") if !value.is_empty() => json!({"command": "set_variable_collection", "id": id(1), "name": value}),
            Some("mode") if !value.is_empty() => {
                // mode:<coll>:<mode>:name
                let (cid, mid) = (id(1), id(3));
                let Some(Asset::VariableCollection(c)) = cid.parse().ok().and_then(|c| self.engine.borrow().document().asset(c).cloned()) else { return };
                let modes: Vec<Value> = c.modes.iter().map(|m| json!({"mode_id": m.mode_id, "name": if m.mode_id == mid { value } else { m.name.as_str() }})).collect();
                json!({"command": "set_variable_collection", "id": cid, "modes": modes})
            }
            Some("var") => {
                let vid = id(1);
                match parts.get(3).copied() {
                    Some("name") if !value.is_empty() => json!({"command": "set_variables", "variables": [{"id": vid, "name": value}]}),
                    Some("val") => {
                        let mode = id(4);
                        let Some(Asset::Variable(v)) = vid.parse().ok().and_then(|v| self.engine.borrow().document().asset(v).cloned()) else { return };
                        let parsed = match (value.strip_prefix('='), v.resolved_type) {
                            (Some(alias), _) => Ok(json!({"alias": alias.trim()})),
                            (None, VariableType::Color) => Ok(json!(format!("#{}", value.trim_start_matches('#')))),
                            (None, VariableType::Float) => value.replace(',', ".").parse::<f64>().map(|f| json!(f)).map_err(|_| ()),
                            (None, VariableType::String) => Ok(json!(value)),
                            (None, VariableType::Boolean) => value.parse::<bool>().map(|b| json!(b)).map_err(|_| ()),
                        };
                        let Ok(val) = parsed else { return self.set_status(format!("'{value}' is not a {} value", type_label(v.resolved_type))) };
                        let mut values = serde_json::Map::new();
                        values.insert(mode, val);
                        json!({"command": "set_variables", "variables": [{"id": vid, "values": values}]})
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        self.run(cmd, cx);
    }

    /// The variables table (collections, modes and values), over the canvas.
    pub(crate) fn variables_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.variables_open {
            return None;
        }
        let assets = self.assets_list();
        let colls: Vec<(NodeId, VariableCollection)> = assets
            .iter()
            .filter_map(|(id, a)| match a {
                Asset::VariableCollection(c) => Some((*id, c.clone())),
                _ => None,
            })
            .collect();
        let current = self.variables_collection.filter(|c| colls.iter().any(|(id, _)| id == c)).or(colls.first().map(|(id, _)| *id));
        self.variables_collection = current;

        let close = icon_button("close-variables", "×").on_click(cx.listener(|this, _, _, cx| {
            this.variables_open = false;
            cx.notify();
        }));
        let new_coll = div()
            .id("new-collection")
            .flex()
            .items_center()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(3.))
            .bg(rgb(BG_FIELD))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .text_color(rgb(TEXT))
            .child("+ Collection")
            .on_click(cx.listener(move |this, _, _, cx| {
                let n = this.assets_list().iter().filter(|(_, a)| matches!(a, Asset::VariableCollection(_))).count() + 1;
                if let Some(r) = this.run(json!({"command": "set_variable_collection", "name": format!("Collection {n}")}), cx) {
                    this.variables_collection = r["id"].as_str().and_then(|s| s.parse().ok());
                }
            }));
        let mut top = div().flex().items_center().gap(px(8.)).child(div().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("Variables"));
        if !colls.is_empty() {
            let names: Vec<SharedString> = colls.iter().map(|(_, c)| SharedString::from(c.name.clone())).collect();
            let selected = current.and_then(|c| colls.iter().position(|(id, _)| *id == c));
            let label = selected.map(|i| names[i].clone()).unwrap_or_default();
            let trigger = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(3.))
                .bg(rgb(BG_FIELD))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .child(div().text_color(rgb(TEXT)).child(label))
                .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
            let ids: Vec<NodeId> = colls.iter().map(|(id, _)| *id).collect();
            top = top.child(self.dropdown("collection", trigger, names, selected, move |this, i, cx| {
                this.variables_collection = ids.get(i).copied();
                cx.notify();
            }, cx));
        }
        top = top.child(new_coll).child(div().flex_1()).child(close);

        let mut body = div().flex().flex_col().gap(px(6.));
        if let Some(cid) = current {
            let c = colls.iter().find(|(id, _)| *id == cid).map(|(_, c)| c.clone()).expect("listed");
            let name = self.field(&format!("coll:{cid}:name"), c.name.clone(), window, cx);
            let rm_coll = icon_button("rm-collection", "−")
                .tooltip(|_, cx| cx.new(|_| Tooltip("Delete collection".into())).into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run(json!({"command": "delete_assets", "ids": [cid.to_string()]}), cx);
                }));
            body = body.child(div().flex().items_center().gap(px(6.)).child(div().w(px(70.)).text_color(rgb(TEXT_MUTED)).child("Collection")).child(div().w(px(200.)).child(name)).child(rm_coll));

            const NAME_W: f32 = 180.;
            const COL_W: f32 = 150.;
            // Header: modes.
            let mut head = div().flex().items_center().gap(px(6.)).child(div().w(px(NAME_W)).flex_none().text_color(rgb(TEXT_MUTED)).child("Name"));
            for m in &c.modes {
                let f = self.field(&format!("mode:{cid}:{}:name", m.mode_id), m.name.clone(), window, cx);
                let mut cell = div().w(px(COL_W)).flex_none().flex().items_center().gap(px(2.)).child(div().flex_1().min_w_0().child(f));
                if c.modes.len() > 1 {
                    let keep: Vec<Value> = c.modes.iter().filter(|x| x.mode_id != m.mode_id).map(|x| json!({"mode_id": x.mode_id, "name": x.name})).collect();
                    cell = cell.child(icon_button(format!("rm-mode-{}", m.mode_id), "−").on_click(cx.listener(move |this, _, _, cx| {
                        this.run(json!({"command": "set_variable_collection", "id": cid.to_string(), "modes": keep.clone()}), cx);
                    })));
                }
                head = head.child(cell);
            }
            let all: Vec<Value> = c.modes.iter().map(|x| json!({"mode_id": x.mode_id, "name": x.name})).collect();
            let next = c.modes.len() + 1;
            head = head.child(
                icon_button("add-mode", "+").tooltip(|_, cx| cx.new(|_| Tooltip("Add mode".into())).into()).on_click(cx.listener(move |this, _, _, cx| {
                    let mut modes = all.clone();
                    modes.push(json!(format!("Mode {next}")));
                    this.run(json!({"command": "set_variable_collection", "id": cid.to_string(), "modes": modes}), cx);
                })),
            );
            body = body.child(head);

            // Rows: variables.
            let doc = self.engine.borrow().document().clone();
            let vars: Vec<(NodeId, fg_model::assets::Variable)> = assets
                .iter()
                .filter_map(|(id, a)| match a {
                    Asset::Variable(v) if v.collection_id == cid => Some((*id, v.clone())),
                    _ => None,
                })
                .collect();
            let mut rows = div().id("variables-rows").flex().flex_col().gap(px(4.)).max_h(px(360.)).overflow_y_scroll();
            for (vid, v) in &vars {
                let vid = *vid;
                let name = self.field(&format!("var:{vid}:name"), v.name.clone(), window, cx);
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .w(px(NAME_W))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().w(px(46.)).flex_none().text_color(rgb(TEXT_MUTED)).child(type_label(v.resolved_type)))
                            .child(div().flex_1().min_w_0().child(name)),
                    );
                for m in &c.modes {
                    let val = v.values_by_mode.get(&m.mode_id).cloned().unwrap_or(Value::Null);
                    let shown = fg_api::variable_value(&doc, vid, None, Some(&m.mode_id));
                    let f = self.field(&format!("var:{vid}:val:{}", m.mode_id), value_text(&doc, &val), window, cx);
                    let mut cell = div().w(px(COL_W)).flex_none().flex().items_center().gap(px(4.));
                    if v.resolved_type == VariableType::Color
                        && let Some(c) = shown.and_then(|s| serde_json::from_value::<fg_model::Color>(s).ok())
                    {
                        cell = cell.child(div().size(px(14.)).flex_none().rounded(px(2.)).border_1().border_color(rgb(BORDER)).bg(crate::canvas::to_rgba(c)));
                    }
                    row = row.child(cell.child(div().flex_1().min_w_0().child(f)));
                }
                row = row.child(
                    icon_button(format!("rm-var-{vid}"), "−").tooltip(|_, cx| cx.new(|_| Tooltip("Delete variable".into())).into()).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.run(json!({"command": "delete_assets", "ids": [vid.to_string()]}), cx);
                        },
                    )),
                );
                rows = rows.child(row);
            }
            if vars.is_empty() {
                rows = rows.child(div().py(px(8.)).text_color(rgb(TEXT_MUTED)).child("No variables yet. Values: hex colors, numbers, text, true/false, or =name to alias another variable."));
            }
            body = body.child(rows);

            let mut add = div().flex().items_center().gap(px(6.)).child(div().text_color(rgb(TEXT_MUTED)).child("Create"));
            for (t, default) in [(VariableType::Color, json!("#000000")), (VariableType::Float, json!(0)), (VariableType::String, json!("")), (VariableType::Boolean, json!(true))] {
                let n = vars.iter().filter(|(_, v)| v.resolved_type == t).count() + 1;
                add = add.child(
                    toggle(format!("add-var-{}", type_label(t)), type_label(t), false).flex_none().px(px(10.)).on_click(cx.listener(move |this, _, _, cx| {
                        this.run(json!({"command": "set_variables", "collection": cid.to_string(), "variables": [
                            {"name": format!("{} {n}", type_label(t).to_lowercase()), "type": t, "values": {"*": default.clone()}}]}), cx);
                    })),
                );
            }
            body = body.child(add);
        } else {
            body = body.child(div().py(px(8.)).text_color(rgb(TEXT_MUTED)).child("Create a collection to start (e.g. Theme, with Light and Dark modes)."));
        }

        Some(
            div()
                .absolute()
                .top(px(48.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("variables-modal")
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .p(px(12.))
                        .max_w(px(760.))
                        .rounded(px(6.))
                        .bg(rgb(BG_PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .shadow_lg()
                        .text_color(rgb(TEXT))
                        .child(top)
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// Variables bound to the layer's properties, and a two-step "+" to bind
    /// one: pick the property, then a variable of a matching type.
    pub(crate) fn bindings_section(&mut self, n: &Node, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let assets = self.assets_list();
        let vars: Vec<(NodeId, String, VariableType)> = assets
            .iter()
            .filter_map(|(id, a)| match a {
                Asset::Variable(v) => Some((*id, v.name.clone(), v.resolved_type)),
                _ => None,
            })
            .collect();
        if vars.is_empty() && n.props.bound_variables.is_empty() {
            return None;
        }
        let id = n.id;
        let fields: Vec<(&'static str, VariableType)> = bindable_fields(n);
        let mut s = section();
        let pending = self.binding_field.clone().filter(|f| fields.iter().any(|(k, _)| k == f));
        let add = {
            let options: Vec<SharedString> = fields.iter().map(|(k, _)| SharedString::from(field_label(k))).collect();
            let keys: Vec<&'static str> = fields.iter().map(|(k, _)| *k).collect();
            self.dropdown("bind-field", icon_trigger(ICON_VARIABLE), options, None, move |this, i, cx| {
                this.binding_field = keys.get(i).map(|k| k.to_string());
                this.open_menu = Some("bind-var".into());
                cx.notify();
            }, cx)
        };
        s = s.child(header("Variables").child(add));
        if let Some(field) = pending {
            let t = fields.iter().find(|(k, _)| *k == field).map(|(_, t)| *t).expect("filtered");
            let matching: Vec<(NodeId, String)> = vars.iter().filter(|(_, _, vt)| *vt == t).map(|(i, n, _)| (*i, n.clone())).collect();
            let options: Vec<SharedString> = matching.iter().map(|(_, n)| SharedString::from(n.clone())).collect();
            let label = if matching.is_empty() { format!("No {} variables", type_label(t).to_lowercase()) } else { "Choose variable…".into() };
            let trigger = div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(3.))
                .bg(rgb(BG_FIELD))
                .child(div().text_color(rgb(TEXT_MUTED)).child(label))
                .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
            let f = field.clone();
            let dd = self.dropdown("bind-var", trigger, options, None, move |this, i, cx| {
                if let Some((vid, _)) = matching.get(i) {
                    this.run(json!({"command": "bind_variable", "ids": [id.to_string()], "field": f, "variable": vid.to_string()}), cx);
                }
                this.binding_field = None;
            }, cx);
            s = s.child(div().flex().items_center().gap(px(8.)).child(div().w(px(80.)).flex_none().text_color(rgb(TEXT)).child(field_label(&field))).child(dd.flex_1()));
        }
        for (field, var) in n.props.bound_variables.clone() {
            let name = self.asset_name(var).unwrap_or_else(|| "?".into());
            let f = field.clone();
            let detach = svg_button(format!("unbind-{field}"), ICON_DETACH)
                .tooltip(|_, cx| cx.new(|_| Tooltip("Detach variable".into())).into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run(json!({"command": "bind_variable", "ids": [id.to_string()], "field": f, "variable": null}), cx);
                }));
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(80.)).flex_none().text_color(rgb(TEXT_MUTED)).child(field_label(&field)))
                    .child(variable_pill(&name).flex_1())
                    .child(detach),
            );
        }
        Some(s)
    }

    /// Whether `n` can choose variable modes (frames, components, instances, pages).
    pub(crate) fn can_set_modes(n: &Node) -> bool {
        n.kind.is_frame_like() || n.kind == NodeKind::Page
    }
}
