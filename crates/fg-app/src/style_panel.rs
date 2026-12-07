//! Properties panel: paints (solid and gradients), effects, blend mode, and
//! a small dropdown menu used by them.

use crate::editor::{Editor, fmt};
use crate::styles_ui::Slot;
use crate::theme::*;
use crate::widgets::*;
use crate::tools::{ICON_EYE, ICON_EYE_OFF, ICON_PAINT_EDIT, ICON_ROTATE};
use fg_model::{BlendMode, Color, ColorStop, Effect, Node, NodeId, Paint};
use gpui::{Context, SharedString, Window, anchored, deferred, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, svg};
use kurbo::Affine;
use serde_json::json;
use std::rc::Rc;
use std::time::{Duration, Instant};

const PAINT_TYPES: [(&str, &str); 6] = [
    ("SOLID", "Solid"),
    ("GRADIENT_LINEAR", "Linear"),
    ("GRADIENT_RADIAL", "Radial"),
    ("GRADIENT_ANGULAR", "Angular"),
    ("GRADIENT_DIAMOND", "Diamond"),
    ("IMAGE", "Image…"),
];

const SCALE_MODES: [(fg_model::ScaleMode, &str); 4] = [
    (fg_model::ScaleMode::Fill, "Fill"),
    (fg_model::ScaleMode::Fit, "Fit"),
    (fg_model::ScaleMode::Crop, "Crop"),
    (fg_model::ScaleMode::Tile, "Tile"),
];

const EFFECT_TYPES: [(&str, &str); 4] = [
    ("DROP_SHADOW", "Drop shadow"),
    ("INNER_SHADOW", "Inner shadow"),
    ("LAYER_BLUR", "Layer blur"),
    ("BACKGROUND_BLUR", "Background blur"),
];

/// A color chip; gradients show their first and last stops.
pub(crate) fn swatch(paint: &Paint, size: f32) -> gpui::Div {
    let chip = div().size(px(size)).flex_none().rounded(px(2.)).border_1().border_color(rgb(BORDER));
    match paint.gradient() {
        Some(g) if g.gradient_stops.len() >= 2 => {
            let first = g.gradient_stops.iter().min_by(|a, b| a.position.total_cmp(&b.position)).expect("non-empty");
            let last = g.gradient_stops.iter().max_by(|a, b| a.position.total_cmp(&b.position)).expect("non-empty");
            chip.bg(linear_gradient(
                90.,
                linear_color_stop(crate::canvas::to_rgba(first.color), 0.),
                linear_color_stop(crate::canvas::to_rgba(last.color), 1.),
            ))
        }
        _ if paint.image().is_some() => chip.bg(rgb(0x5a5a5a)).flex().items_center().justify_center().child(
            svg().size(px(size - 4.)).data(crate::tools::ICON_IMAGE.as_bytes()).text_color(rgb(TEXT)),
        ),
        _ => chip.bg(crate::canvas::to_rgba(paint.primary_color())),
    }
}

fn color_chip(c: Color, size: f32) -> gpui::Div {
    div().size(px(size)).flex_none().rounded(px(2.)).border_1().border_color(rgb(BORDER)).bg(crate::canvas::to_rgba(c))
}

fn hex6(c: Color) -> String {
    c.with_alpha(1.0).to_string().trim_start_matches('#').to_string()
}

fn parse_hex(value: &str) -> Result<Color, String> {
    format!("#{}", value.trim().trim_start_matches('#')).parse::<Color>().map_err(|_| format!("'{value}' is not a hex color"))
}

fn parse_num(value: &str) -> Result<f64, String> {
    value.trim_end_matches(['%', '°']).trim().replace(',', ".").parse::<f64>().map_err(|_| format!("'{value}' is not a number"))
}

/// Applies a committed field `path` (after "paint:<list>:") to `paints`.
/// Paths: `i:hex`, `i:opacity`, `i:stop:j:hex`, `i:stop:j:pos`.
pub(crate) fn edit_paint(paints: &mut [Paint], path: &[&str], value: &str) -> Result<(), String> {
    let i: usize = path.first().and_then(|i| i.parse().ok()).ok_or("bad field")?;
    let Some(paint) = paints.get_mut(i) else { return Ok(()) };
    match &path[1..] {
        ["hex"] => {
            let c = parse_hex(value)?;
            if let Paint::Solid { color, .. } = paint {
                // A 6-digit value keeps the color's alpha.
                let keep = value.trim().trim_start_matches('#').len() <= 6;
                *color = if keep { c.with_alpha(color.a) } else { c };
            }
        }
        ["opacity"] => paint.set_opacity((parse_num(value)? / 100.0).clamp(0.0, 1.0)),
        ["stop", j, field] => {
            let j: usize = j.parse().map_err(|_| "bad field")?;
            let Some(stop) = paint.gradient_mut().and_then(|g| g.gradient_stops.get_mut(j)) else { return Ok(()) };
            match *field {
                "hex" => {
                    let c = parse_hex(value)?;
                    let keep = value.trim().trim_start_matches('#').len() <= 6;
                    stop.color = if keep { c.with_alpha(stop.color.a) } else { c };
                }
                "pos" => stop.position = (parse_num(value)? / 100.0).clamp(0.0, 1.0),
                _ => return Err("bad field".into()),
            }
        }
        _ => return Err("bad field".into()),
    }
    Ok(())
}

/// Applies a committed field `path` (after "effect:") to `effects`.
/// Paths: `i:x`, `i:y`, `i:radius`, `i:spread`, `i:hex`, `i:alpha`.
pub(crate) fn edit_effect(effects: &mut [Effect], path: &[&str], value: &str) -> Result<(), String> {
    let (Some(i), Some(field)) = (path.first().and_then(|i| i.parse::<usize>().ok()), path.get(1)) else {
        return Err("bad field".into());
    };
    let Some(e) = effects.get_mut(i) else { return Ok(()) };
    match e {
        Effect::DropShadow { color, offset, radius, spread, .. } | Effect::InnerShadow { color, offset, radius, spread, .. } => match *field {
            "x" => offset.x = parse_num(value)?,
            "y" => offset.y = parse_num(value)?,
            "radius" => *radius = parse_num(value)?.max(0.0),
            "spread" => *spread = parse_num(value)?,
            "hex" => {
                let c = parse_hex(value)?;
                let keep = value.trim().trim_start_matches('#').len() <= 6;
                *color = if keep { c.with_alpha(color.a) } else { c };
            }
            "alpha" => color.a = (parse_num(value)? / 100.0).clamp(0.0, 1.0) as f32,
            _ => return Err("bad field".into()),
        },
        Effect::LayerBlur { radius, .. } | Effect::BackgroundBlur { radius, .. } => match *field {
            "radius" => *radius = parse_num(value)?.max(0.0),
            _ => return Err("bad field".into()),
        },
    }
    Ok(())
}

/// Rotates a gradient 90° clockwise inside the layer's box.
pub(crate) fn rotate_gradient(t: &fg_model::Transform) -> fg_model::Transform {
    let m = Affine::new([t[0][0], t[1][0], t[0][1], t[1][1], t[0][2], t[1][2]]);
    // Box rotation (x, y) -> (1 - y, x); the gradient transform takes its inverse.
    let r_inv = Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 1.0]);
    let c = (m * r_inv).as_coeffs();
    let round = |v: f64| (v * 1e9).round() / 1e9 + 0.0;
    [[round(c[0]), round(c[2]), round(c[4])], [round(c[1]), round(c[3]), round(c[5])]]
}

/// A stop between the two last ones (or at the middle), with the gradient's color there.
pub(crate) fn new_stop(stops: &[ColorStop]) -> ColorStop {
    let mut sorted = stops.to_vec();
    sorted.sort_by(|a, b| a.position.total_cmp(&b.position));
    // Widest gap.
    let gap = sorted.windows(2).max_by(|a, b| (a[1].position - a[0].position).total_cmp(&(b[1].position - b[0].position)));
    match gap {
        Some([a, b]) => {
            let mix = |x: f32, y: f32| (x + y) / 2.0;
            ColorStop {
                position: (a.position + b.position) / 2.0,
                color: Color { r: mix(a.color.r, b.color.r), g: mix(a.color.g, b.color.g), b: mix(a.color.b, b.color.b), a: mix(a.color.a, b.color.a) },
            }
        }
        _ => ColorStop { position: 0.5, color: sorted.first().map_or(Color::BLACK, |s| s.color) },
    }
}

impl Editor {
    /// A dropdown: `trigger` opens a menu with `options`; picking one calls `on_pick`.
    pub(crate) fn dropdown(
        &mut self,
        key: &str,
        trigger: impl IntoElement,
        options: Vec<SharedString>,
        selected: Option<usize>,
        on_pick: impl Fn(&mut Editor, usize, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let open = self.open_menu.as_deref() == Some(key);
        let k = key.to_string();
        let button = div().id(SharedString::from(format!("dd-{key}"))).child(trigger).on_click(cx.listener(move |this, _, _, cx| {
            // A click that just closed this menu (mouse down outside it) shouldn't reopen it.
            let just_closed = this.menu_closed.as_ref().is_some_and(|(m, at)| *m == k && at.elapsed() < Duration::from_millis(400));
            this.menu_closed = None;
            this.open_menu = if this.open_menu.as_deref() == Some(k.as_str()) || just_closed { None } else { Some(k.clone()) };
            cx.notify();
        }));
        let mut wrap = div().flex().flex_col().child(button);
        if open {
            let pick = Rc::new(on_pick);
            let k = key.to_string();
            let mut list = div()
                .id(SharedString::from(format!("menu-{key}")))
                .occlude()
                .flex()
                .flex_col()
                .py(px(4.))
                .min_w(px(140.))
                .bg(rgb(BG_PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(4.))
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    this.open_menu = None;
                    this.menu_closed = Some((k.clone(), Instant::now()));
                    cx.notify();
                }));
            for (i, label) in options.into_iter().enumerate() {
                let pick = pick.clone();
                let active = selected == Some(i);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("menu-{key}-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(24.))
                        .px(px(8.))
                        .text_color(rgb(TEXT))
                        .hover(|s| s.bg(rgb(BG_SELECTED)))
                        .child(div().w(px(10.)).text_color(rgb(TEXT_MUTED)).child(if active { "✓" } else { "" }))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_menu = None;
                            pick(this, i, cx);
                            cx.notify();
                        })),
                );
            }
            wrap = wrap.child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(list)).with_priority(1));
        }
        wrap
    }

    /// Fills of the characters selected in the text being edited (when the
    /// selection is inside `id`): the Fill section edits those instead.
    pub(crate) fn range_fills(&self, id: NodeId, cx: &gpui::App) -> Option<Vec<Paint>> {
        let node = self.text_edit.as_ref().map(|(e, _)| e.read(cx).node).filter(|n| *n == id)?;
        let st = self.shown_text_style(cx)?;
        Some(st.fills.unwrap_or_else(|| self.engine.borrow().document().get(node).map(|n| n.props.fills.clone()).unwrap_or_default()))
    }

    fn edit_paints(&mut self, id: NodeId, key: &'static str, f: impl FnOnce(&mut Vec<Paint>), cx: &mut Context<Self>) {
        if key == "fills"
            && let Some(mut paints) = self.range_fills(id, cx)
        {
            f(&mut paints);
            self.apply_text_style(json!({"fills": paints}), cx);
            return;
        }
        let paints = {
            let e = self.engine.borrow();
            let Some(n) = e.document().get(id) else { return };
            let mut p = if key == "fills" { n.props.fills.clone() } else { n.props.strokes.clone() };
            f(&mut p);
            p
        };
        self.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), key: paints}]}), cx);
    }

    fn edit_effects(&mut self, id: NodeId, f: impl FnOnce(&mut Vec<Effect>), cx: &mut Context<Self>) {
        let effects = {
            let e = self.engine.borrow();
            let Some(n) = e.document().get(id) else { return };
            let mut v = n.props.effects.clone();
            f(&mut v);
            v
        };
        self.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "effects": effects}]}), cx);
    }

    /// Applies a committed `paint:*` / `effect:*` field to every selected layer.
    pub(crate) fn apply_style_field(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        let parts: Vec<&str> = key.split(':').collect();
        if let ["paint", "fills", rest @ ..] = parts.as_slice()
            && let Some((id, _, _)) = self.text_range_target(cx)
            && let Some(mut paints) = self.range_fills(id, cx)
        {
            match edit_paint(&mut paints, rest, value) {
                Ok(_) => self.apply_text_style(json!({"fills": paints}), cx),
                Err(e) => self.set_status(e),
            }
            return;
        }
        let nodes: Vec<(NodeId, fg_model::Props)> = {
            let e = self.engine.borrow();
            e.selection().iter().filter_map(|id| e.document().get(*id)).map(|n| (n.id, n.props.clone())).collect()
        };
        let mut updates = vec![];
        for (id, p) in nodes {
            let result = match parts.as_slice() {
                ["paint", list @ ("fills" | "strokes"), rest @ ..] => {
                    let mut paints = if *list == "fills" { p.fills } else { p.strokes };
                    edit_paint(&mut paints, rest, value).map(|_| json!({"id": id.to_string(), *list: paints}))
                }
                ["effect", rest @ ..] => {
                    let mut effects = p.effects;
                    edit_effect(&mut effects, rest, value).map(|_| json!({"id": id.to_string(), "effects": effects}))
                }
                _ => return,
            };
            match result {
                Ok(u) => updates.push(u),
                Err(e) => return self.set_status(e),
            }
        }
        self.run(json!({"command": "update_nodes", "updates": updates}), cx);
    }

    /// Blend mode dropdown for the layer section.
    pub(crate) fn blend_row(&mut self, n: &Node, cx: &mut Context<Self>) -> gpui::Div {
        let id = n.id;
        let current = n.props.blend_mode;
        let trigger = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(24.))
            .px(px(6.))
            .rounded(px(3.))
            .bg(rgb(BG_FIELD))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(div().text_color(rgb(TEXT)).child(current.label()))
            .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
        let options = BlendMode::ALL.iter().map(|b| SharedString::from(b.label())).collect();
        let selected = BlendMode::ALL.iter().position(|b| *b == current);
        let dd = self.dropdown("blend", trigger, options, selected, move |this, i, cx| {
            let mode = serde_json::to_value(BlendMode::ALL[i]).expect("serializable");
            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "blend_mode": mode}]}), cx);
        }, cx);
        div().flex().items_center().gap(px(8.)).child(div().w(px(36.)).text_color(rgb(TEXT_MUTED)).child("Blend")).child(dd.flex_1())
    }

    pub(crate) fn paints_section(&mut self, title: &'static str, key: &'static str, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let paints = if key == "fills" { node.props.fills.clone() } else { node.props.strokes.clone() };
        let id = node.id;
        let default = if key == "fills" { "#D9D9D9" } else { "#000000" };
        let add = icon_button(format!("add-{key}"), "+").on_click(cx.listener(move |this, _, _, cx| {
            this.edit_paints(id, key, |p| p.push(Paint::solid(default.parse().expect("valid"))), cx);
        }));
        let slot = if key == "fills" { Slot::Fill } else { Slot::Stroke };
        let picker = self.style_picker(slot, node, cx);
        let styled = self.applied_style_row(slot, node, window, cx);
        let buttons = div().flex().items_center().gap(px(2.)).child(picker).when(styled.is_none(), |d| d.child(add));
        let mut s = section().child(header(title).child(buttons));
        // With a style applied, the style row stands for the paints (like Figma).
        let shown = match styled {
            Some(row) => {
                s = s.child(row);
                Vec::new()
            }
            None => paints.clone(),
        };
        for (i, paint) in shown.iter().enumerate().rev() {
            let visible = paint.is_visible();
            let type_index = PAINT_TYPES.iter().position(|(t, _)| *t == paint.type_name());
            let options = PAINT_TYPES.iter().map(|(_, l)| SharedString::from(*l)).collect();
            let chip = self.dropdown(&format!("ptype-{key}-{i}"), swatch(paint, 16.).cursor_pointer(), options, type_index, move |this, t, cx| {
                if PAINT_TYPES[t].0 == "IMAGE" {
                    return this.pick_image_paint(id, key, i, cx);
                }
                this.edit_paints(id, key, |p| {
                    if let Some(new) = p.get(i).and_then(|old| old.convert(PAINT_TYPES[t].0)) {
                        p[i] = new;
                    }
                }, cx);
            }, cx);
            let opacity = self.field(&format!("paint:{key}:{i}:opacity"), format!("{}%", fmt(paint.opacity() * 100.0)), window, cx);
            let eye = svg_button(format!("vis-{key}-{i}"), if visible { ICON_EYE } else { ICON_EYE_OFF }).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_paints(id, key, |p| {
                    if let Some(x) = p.get_mut(i) {
                        x.set_visible(!visible);
                    }
                }, cx);
            }));
            let remove = icon_button(format!("rm-{key}-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                this.edit_paints(id, key, |p| {
                    if i < p.len() {
                        p.remove(i);
                    }
                }, cx);
            }));
            let middle: gpui::AnyElement = match paint {
                Paint::Solid { color, .. } => match self.bound_paint_pill(node, key, i, cx) {
                    Some(pill) => pill.into_any_element(),
                    None => self.field(&format!("paint:{key}:{i}:hex"), hex6(*color), window, cx).into_any_element(),
                },
                Paint::Image(img) => {
                    let current = img.scale_mode;
                    let trigger = div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(24.))
                        .px(px(4.))
                        .rounded(px(3.))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .child(div().text_color(rgb(TEXT)).child(SCALE_MODES.iter().find(|(m, _)| *m == current).map_or("Fill", |(_, l)| *l)))
                        .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
                    let options = SCALE_MODES.iter().map(|(_, l)| SharedString::from(*l)).collect();
                    let selected = SCALE_MODES.iter().position(|(m, _)| *m == current);
                    self.dropdown(&format!("scale-{key}-{i}"), trigger, options, selected, move |this, m, cx| {
                        this.edit_paints(id, key, |p| {
                            if let Some(Paint::Image(img)) = p.get_mut(i) {
                                img.scale_mode = SCALE_MODES[m].0;
                            }
                        }, cx);
                    }, cx)
                    .into_any_element()
                }
                _ => div().text_color(rgb(TEXT)).child(PAINT_TYPES[type_index.unwrap_or(1)].1).into_any_element(),
            };
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(!visible, |d| d.opacity(0.5))
                .child(chip)
                .child(div().flex_1().min_w_0().child(middle))
                .child(div().w(px(44.)).flex_none().child(opacity));
            if paint.gradient().is_some() {
                row = row.child(svg_button(format!("rot-{key}-{i}"), ICON_ROTATE).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_paints(id, key, |p| {
                        if let Some(g) = p.get_mut(i).and_then(Paint::gradient_mut) {
                            g.gradient_transform = rotate_gradient(&g.gradient_transform);
                        }
                    }, cx);
                })));
            }
            if crate::paint_edit_ui::editable(paint) && self.range_fills(id, cx).is_none() {
                let stroke = key == "strokes";
                let active = self.paint_edit.as_ref().is_some_and(|e| e.id == id && e.stroke == stroke && e.index == i);
                row = row.child(
                    svg_button(format!("edit-{key}-{i}"), ICON_PAINT_EDIT)
                        .when(active, |d| d.bg(rgb(BG_HOVER)))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_paint_edit(id, stroke, i, cx))),
                );
            }
            s = s.child(row.child(eye).child(remove));
            if let Some(g) = paint.gradient() {
                s = s.child(self.stops_editor(id, key, i, &g.gradient_stops, window, cx));
            }
        }
        if key == "strokes" && !paints.is_empty() {
            let weight = self.field("stroke_weight", fmt(node.props.stroke_weight), window, cx);
            let align = node.props.stroke_align;
            let mut aligns = div().flex().gap(px(2.)).flex_1();
            for (label, value) in [("Inside", "INSIDE"), ("Center", "CENTER"), ("Outside", "OUTSIDE")] {
                let active = serde_json::to_value(align).ok().and_then(|v| v.as_str().map(String::from)).as_deref() == Some(value);
                aligns = aligns.child(toggle(format!("sa-{value}"), label, active).on_click(cx.listener(move |this, _, _, cx| {
                    this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "stroke_align": value}]}), cx);
                })));
            }
            s = s.child(div().flex().gap(px(8.)).child(div().w(px(70.)).child(labeled_auto("W", weight))).child(aligns));
            let dash_text = node.props.dash_pattern.iter().map(|d| fmt(*d)).collect::<Vec<_>>().join(", ");
            let dash = self.field("dash", if dash_text.is_empty() { "Solid".into() } else { dash_text }, window, cx);
            let join = self.enum_dropdown("join", serde_json::to_value(node.props.stroke_join).unwrap_or_default(), &[("MITER", "Miter"), ("BEVEL", "Bevel"), ("ROUND", "Round")], id, "stroke_join", cx);
            let mut row = div().flex().items_center().gap(px(8.)).child(labeled_auto("Dash", dash)).child(join);
            if node.kind == fg_model::NodeKind::Vector {
                let cap = self.enum_dropdown("cap", serde_json::to_value(node.props.stroke_cap).unwrap_or_default(), &[("NONE", "Butt"), ("ROUND", "Round"), ("SQUARE", "Square")], id, "stroke_cap", cx);
                row = row.child(cap);
            }
            s = s.child(row);
        }
        s
    }

    /// Small dropdown bound to an enum property (by its JSON names).
    fn enum_dropdown<T: Into<serde_json::Value>>(
        &mut self,
        key: &str,
        current: T,
        options: &'static [(&'static str, &'static str)],
        id: NodeId,
        prop: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let cur: serde_json::Value = current.into();
        let cur = cur.as_str().unwrap_or_default().to_string();
        let selected = options.iter().position(|(v, _)| *v == cur);
        let trigger = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .px(px(4.))
            .rounded(px(3.))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(div().text_color(rgb(TEXT)).child(selected.map_or("—", |i| options[i].1)))
            .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
        let labels = options.iter().map(|(_, l)| SharedString::from(*l)).collect();
        self.dropdown(key, trigger, labels, selected, move |this, i, cx| {
            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), prop: options[i].0}]}), cx);
        }, cx)
    }

    fn stops_editor(&mut self, id: NodeId, key: &'static str, i: usize, stops: &[ColorStop], window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let mut order: Vec<usize> = (0..stops.len()).collect();
        order.sort_by(|a, b| stops[*a].position.total_cmp(&stops[*b].position));
        let can_remove = stops.len() > 2;
        let add = icon_button(format!("addstop-{key}-{i}"), "+").on_click(cx.listener(move |this, _, _, cx| {
            this.edit_paints(id, key, |p| {
                if let Some(g) = p.get_mut(i).and_then(Paint::gradient_mut) {
                    let stop = new_stop(&g.gradient_stops);
                    g.gradient_stops.push(stop);
                }
            }, cx);
        }));
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pl(px(22.))
            .child(div().flex().items_center().justify_between().child(div().text_color(rgb(TEXT_MUTED)).child("Stops")).child(add));
        for j in order {
            let stop = stops[j];
            let pos = self.field(&format!("paint:{key}:{i}:stop:{j}:pos"), format!("{}%", fmt((stop.position * 100.0 * 10.0).round() / 10.0)), window, cx);
            let hex = self.field(&format!("paint:{key}:{i}:stop:{j}:hex"), stop.color.to_string().trim_start_matches('#').to_string(), window, cx);
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(44.)).flex_none().child(pos))
                .child(color_chip(stop.color, 12.))
                .child(div().flex_1().min_w_0().child(hex));
            if can_remove {
                row = row.child(icon_button(format!("rmstop-{key}-{i}-{j}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_paints(id, key, |p| {
                        if let Some(g) = p.get_mut(i).and_then(Paint::gradient_mut)
                            && j < g.gradient_stops.len()
                        {
                            g.gradient_stops.remove(j);
                        }
                    }, cx);
                })));
            }
            col = col.child(row);
        }
        col
    }

    pub(crate) fn effects_section(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let id = node.id;
        let effects = node.props.effects.clone();
        let add = icon_button("add-effect", "+").on_click(cx.listener(move |this, _, _, cx| {
            this.edit_effects(id, |v| v.push(Effect::default_of("DROP_SHADOW").expect("known type")), cx);
        }));
        let picker = self.style_picker(Slot::Effect, node, cx);
        let styled = self.applied_style_row(Slot::Effect, node, window, cx);
        let buttons = div().flex().items_center().gap(px(2.)).child(picker).when(styled.is_none(), |d| d.child(add));
        let mut s = section().child(header("Effects").child(buttons));
        let effects = match styled {
            Some(row) => {
                s = s.child(row);
                Vec::new()
            }
            None => effects,
        };
        for (i, effect) in effects.iter().enumerate().rev() {
            let visible = effect.is_visible();
            let type_index = EFFECT_TYPES.iter().position(|(t, _)| *t == effect.type_name());
            let trigger = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(6.))
                .rounded(px(3.))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .child(div().text_color(rgb(TEXT)).child(EFFECT_TYPES[type_index.unwrap_or(0)].1))
                .child(div().text_color(rgb(TEXT_MUTED)).child("▾"));
            let options = EFFECT_TYPES.iter().map(|(_, l)| SharedString::from(*l)).collect();
            let dd = self.dropdown(&format!("etype-{i}"), trigger, options, type_index, move |this, t, cx| {
                this.edit_effects(id, |v| {
                    if let Some(new) = v.get(i).and_then(|e| e.convert(EFFECT_TYPES[t].0)) {
                        v[i] = new;
                    }
                }, cx);
            }, cx);
            let eye = svg_button(format!("evis-{i}"), if visible { ICON_EYE } else { ICON_EYE_OFF }).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_effects(id, |v| {
                    if let Some(e) = v.get_mut(i) {
                        e.set_visible(!visible);
                    }
                }, cx);
            }));
            let remove = icon_button(format!("erm-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                this.edit_effects(id, |v| {
                    if i < v.len() {
                        v.remove(i);
                    }
                }, cx);
            }));
            s = s.child(div().flex().items_center().gap(px(6.)).child(dd.flex_1()).child(eye).child(remove));
            let mut body = div().flex().flex_col().gap(px(4.)).when(!visible, |d| d.opacity(0.5));
            match effect {
                Effect::DropShadow { color, offset, radius, spread, .. } | Effect::InnerShadow { color, offset, radius, spread, .. } => {
                    let x = self.field(&format!("effect:{i}:x"), fmt(offset.x), window, cx);
                    let y = self.field(&format!("effect:{i}:y"), fmt(offset.y), window, cx);
                    let r = self.field(&format!("effect:{i}:radius"), fmt(*radius), window, cx);
                    let sp = self.field(&format!("effect:{i}:spread"), fmt(*spread), window, cx);
                    let hex = self.field(&format!("effect:{i}:hex"), hex6(*color), window, cx);
                    let alpha = self.field(&format!("effect:{i}:alpha"), format!("{}%", fmt((color.a as f64 * 100.0).round())), window, cx);
                    body = body
                        .child(div().flex().gap(px(8.)).child(labeled_auto("X", x)).child(labeled_auto("Y", y)))
                        .child(div().flex().gap(px(8.)).child(labeled_auto("Blur", r)).child(labeled_auto("Spread", sp)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(color_chip(*color, 16.))
                                .child(div().flex_1().min_w_0().child(hex))
                                .child(div().w(px(44.)).flex_none().child(alpha)),
                        );
                }
                Effect::LayerBlur { radius, .. } | Effect::BackgroundBlur { radius, .. } => {
                    let r = self.field(&format!("effect:{i}:radius"), fmt(*radius), window, cx);
                    body = body.child(div().flex().gap(px(8.)).child(labeled_auto("Blur", r)).child(div().flex_1()));
                    if matches!(effect, Effect::BackgroundBlur { .. }) {
                        body = body.child(div().text_color(rgb(TEXT_MUTED)).child("Not rendered yet"));
                    }
                }
            }
            s = s.child(body);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;

    #[test]
    fn rotate_gradient_cycles_directions() {
        let down = rotate_gradient(&fg_model::IDENTITY);
        assert_eq!(down, [[0.0, 1.0, 0.0], [-1.0, 0.0, 1.0]], "left→right becomes top→bottom");
        let left = rotate_gradient(&down);
        assert_eq!(left, [[-1.0, 0.0, 1.0], [0.0, -1.0, 1.0]], "then right→left");
        let full = rotate_gradient(&rotate_gradient(&left));
        assert_eq!(full, fg_model::IDENTITY);
        // The start of the gradient (0, .5 in gradient space) sits at the box's top after one turn.
        let m = Affine::new([down[0][0], down[1][0], down[0][1], down[1][1], down[0][2], down[1][2]]);
        let start = m.inverse() * Point::new(0.0, 0.5);
        assert!((start.x - 0.5).abs() < 1e-9 && start.y.abs() < 1e-9, "{start:?}");
    }

    #[test]
    fn edit_paint_fields() {
        let mut paints = vec![Paint::solid(Color::WHITE.with_alpha(0.5)), Paint::solid(Color::WHITE).convert("GRADIENT_LINEAR").unwrap()];
        edit_paint(&mut paints, &["0", "hex"], "FF0000").unwrap();
        assert_eq!(paints[0].primary_color(), Color::rgb(1.0, 0.0, 0.0).with_alpha(0.5), "6-digit hex keeps alpha");
        edit_paint(&mut paints, &["0", "opacity"], "40%").unwrap();
        assert_eq!(paints[0].opacity(), 0.4);
        edit_paint(&mut paints, &["1", "stop", "1", "pos"], "75").unwrap();
        edit_paint(&mut paints, &["1", "stop", "0", "hex"], "#00FF00FF").unwrap();
        let g = paints[1].gradient().unwrap();
        assert_eq!(g.gradient_stops[1].position, 0.75);
        assert_eq!(g.gradient_stops[0].color, "#00FF00".parse().unwrap());
        assert!(edit_paint(&mut paints, &["0", "hex"], "zz").is_err());
    }

    #[test]
    fn edit_effect_fields() {
        let mut effects = vec![Effect::default_of("DROP_SHADOW").unwrap(), Effect::default_of("LAYER_BLUR").unwrap()];
        edit_effect(&mut effects, &["0", "y"], "12").unwrap();
        edit_effect(&mut effects, &["0", "alpha"], "50%").unwrap();
        edit_effect(&mut effects, &["1", "radius"], "-3").unwrap();
        assert!(matches!(effects[0], Effect::DropShadow { offset, color, .. } if offset.y == 12.0 && (color.a - 0.5).abs() < 1e-6));
        assert_eq!(effects[1].radius(), 0.0);
        assert!(edit_effect(&mut effects, &["1", "spread"], "3").is_err());
        let inner = effects[0].convert("INNER_SHADOW").unwrap();
        assert!(matches!(inner, Effect::InnerShadow { offset, .. } if offset.y == 12.0));
    }

    #[test]
    fn new_stop_splits_widest_gap() {
        let stops = [
            ColorStop { position: 0.0, color: Color::BLACK },
            ColorStop { position: 0.2, color: Color::BLACK },
            ColorStop { position: 1.0, color: Color::WHITE },
        ];
        let s = new_stop(&stops);
        assert!((s.position - 0.6).abs() < 1e-9);
        assert!((s.color.r - 0.5).abs() < 1e-6);
    }
}
