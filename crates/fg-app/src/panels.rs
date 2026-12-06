//! Side panels and the floating toolbar.

use crate::editor::{Editor, fmt};
use crate::text_field::TextField;
use crate::theme::*;
use crate::tools::Tool;
use fg_model::{Node, NodeId, NodeKind, Paint, TextAlign, TextAutoResize};
use gpui::{AnyElement, Context, Entity, SharedString, Window, div, prelude::*, px, rgb, svg, uniform_list};
use serde_json::json;

/// Main component name and number of overrides inside an instance.
fn this_doc_main(this: &Editor, n: &Node) -> (String, usize) {
    let e = this.engine.borrow();
    let doc = e.document();
    let main = n
        .props
        .component_id
        .and_then(|c| fg_api::variants::set_of(doc, c).or(Some(c)))
        .and_then(|c| doc.get(c))
        .map_or("(deleted component)".to_string(), |c| c.props.name.clone());
    let count = doc.descendants(n.id).iter().filter_map(|d| doc.get(*d)).map(|d| d.props.overridden.len()).sum();
    (main, count)
}

fn n_kind_is_text(this: &Editor, id: NodeId) -> bool {
    this.engine.borrow().document().get(id).is_some_and(|n| n.kind == NodeKind::Text)
}

fn kind_glyph(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Frame => "#",
        NodeKind::Component => "❖",
        NodeKind::Instance => "◇",
        NodeKind::ComponentSet => "◈",
        NodeKind::Group => "◫",
        NodeKind::Rectangle => "□",
        NodeKind::Ellipse => "○",
        NodeKind::Text => "T",
        NodeKind::Page | NodeKind::Document => "",
    }
}

fn section_title(title: &'static str) -> gpui::Div {
    div().px(px(16.)).pt(px(12.)).pb(px(6.)).text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)
}

fn section() -> gpui::Div {
    div().flex().flex_col().gap(px(6.)).px(px(16.)).py(px(12.)).border_b_1().border_color(rgb(BORDER))
}

fn header(title: impl Into<SharedString>) -> gpui::Div {
    div().flex().items_center().justify_between().h(px(20.)).child(
        div().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.into()),
    )
}

/// Labeled input, Figma-style: a short muted prefix inside the field row.
fn labeled(prefix: &'static str, field: Entity<TextField>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_1()
        .min_w_0()
        .child(div().w(px(14.)).flex_none().text_color(rgb(TEXT_MUTED)).child(prefix))
        .child(div().flex_1().min_w_0().child(field))
}

fn row2(a: impl IntoElement, b: impl IntoElement) -> gpui::Div {
    div().flex().gap(px(8.)).child(a).child(b)
}

fn icon_button(id: impl Into<SharedString>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(3.))
        .text_color(rgb(TEXT_MUTED))
        .hover(|s| s.bg(rgb(BG_HOVER)).text_color(rgb(TEXT)))
        .child(label)
}

fn toggle(id: impl Into<SharedString>, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.))
        .flex_1()
        .rounded(px(3.))
        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
        .bg(rgb(if active { BG_HOVER } else { BG_FIELD }))
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(label)
}

impl Editor {
    pub(crate) fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".to_string(), |s| s.to_string_lossy().to_string());
        let dirty = self.engine.borrow().document().version() != self.saved_version;
        if dirty { format!("{name} •") } else { name }
    }

    /// Flattened layer rows (depth, id, has children), cached per document
    /// version / page / collapse state.
    fn refresh_layer_rows(&mut self) {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let page = engine.current_page();
        // Reveal selected layers inside collapsed parents.
        for id in engine.selection() {
            let mut cur = doc.get(*id).and_then(|n| n.parent);
            while let Some(p) = cur {
                if self.collapsed.remove(&p) {
                    self.collapse_gen += 1;
                }
                cur = doc.get(p).and_then(|n| n.parent);
            }
        }
        let key = (doc.version(), page, self.collapse_gen);
        if self.layer_rows_key == Some(key) {
            return;
        }
        let mut rows = vec![];
        let mut stack: Vec<(usize, NodeId)> = doc.get(page).map(|p| p.children.iter().map(|c| (0, *c)).collect()).unwrap_or_default();
        // Children are bottom-to-top; the panel lists top-most first.
        while let Some((depth, id)) = stack.pop() {
            let Some(n) = doc.get(id) else { continue };
            rows.push((depth, id, !n.children.is_empty()));
            if !self.collapsed.contains(&id) {
                stack.extend(n.children.iter().map(|c| (depth + 1, *c)));
            }
        }
        self.layer_rows = std::rc::Rc::new(rows);
        self.layer_rows_key = Some(key);
    }

    fn render_layer_rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        let rows = self.layer_rows.clone();
        let engine = self.engine.borrow();
        let doc = engine.document();
        let selection = engine.selection();
        rows[range.start.min(rows.len())..range.end.min(rows.len())]
            .iter()
            .filter_map(|&(depth, id, has_children)| {
                let n = doc.get(id)?;
                let selected = selection.contains(&id);
                let hidden = !n.props.visible;
                let collapsed = self.collapsed.contains(&id);
                Some(
                    div()
                        .id(SharedString::from(format!("layer-{id}")))
                        .group("layer")
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(8. + depth as f32 * 14.))
                        .pr(px(8.))
                        .h(px(28.))
                        .text_color(rgb(if hidden {
                            TEXT_MUTED
                        } else if matches!(n.kind, NodeKind::Component | NodeKind::Instance | NodeKind::ComponentSet) {
                            COMPONENT
                        } else {
                            TEXT
                        }))
                        .when(selected, |d| d.bg(rgb(BG_SELECTED)))
                        .when(!selected, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                            this.stop_text_edit(window, cx);
                            let mut e = this.engine.borrow_mut();
                            let mut sel = e.selection().to_vec();
                            if ev.modifiers().shift {
                                if let Some(i) = sel.iter().position(|s| *s == id) {
                                    sel.remove(i);
                                } else {
                                    sel.push(id);
                                }
                            } else {
                                sel = vec![id];
                            }
                            e.select(sel);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id(SharedString::from(format!("fold-{id}")))
                                .w(px(12.))
                                .text_color(rgb(TEXT_MUTED))
                                .when(has_children, |d| {
                                    d.child(if collapsed { "▸" } else { "▾" }).on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !this.collapsed.remove(&id) {
                                            this.collapsed.insert(id);
                                        }
                                        this.collapse_gen += 1;
                                        cx.notify();
                                    }))
                                }),
                        )
                        .child(div().w(px(14.)).text_color(rgb(if matches!(n.kind, NodeKind::Component | NodeKind::Instance | NodeKind::ComponentSet) { COMPONENT } else { TEXT_MUTED })).child(kind_glyph(n.kind)))
                        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(n.props.name.clone())))
                        .child(
                            div()
                                .id(SharedString::from(format!("vis-{id}")))
                                .px(px(4.))
                                .text_color(rgb(TEXT_MUTED))
                                .when(!hidden, |d| d.invisible().group_hover("layer", |s| s.visible()))
                                .hover(|s| s.text_color(rgb(TEXT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "visible": hidden}]}), cx);
                                }))
                                .child(if hidden { "hidden" } else { "hide" }),
                        ),
                )
            })
            .collect()
    }

    pub(crate) fn layers_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_layer_rows();
        let engine = self.engine.borrow();
        let doc = engine.document();
        let pages: Vec<_> = doc
            .pages()
            .iter()
            .map(|p| (*p, doc.get(*p).map(|n| n.props.name.clone()).unwrap_or_default(), *p == engine.current_page()))
            .collect();
        drop(engine);

        let page_rows = pages.into_iter().map(|(id, name, current)| {
            div()
                .id(SharedString::from(format!("page-{id}")))
                .px(px(16.))
                .py(px(5.))
                .text_color(rgb(if current { TEXT } else { TEXT_MUTED }))
                .when(current, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.stop_text_edit(window, cx);
                    this.engine.borrow_mut().set_page(id);
                    this.needs_fit = true;
                    cx.notify();
                }))
                .child(name)
        });
        let count = self.layer_rows.len();

        let body: AnyElement = if self.assets_tab_open {
            self.assets_tab(window, cx)
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(section_title("Pages"))
                .child(div().flex().flex_col().pb(px(8.)).border_b_1().border_color(rgb(BORDER)).children(page_rows))
                .child(section_title("Layers"))
                .child(
                    uniform_list("layers", count, cx.processor(|this, range, _, cx| this.render_layer_rows(range, cx)))
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                )
                .into_any_element()
        };
        div()
            .w(px(240.))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .px(px(16.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .text_color(rgb(TEXT))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(13.))
                    .child(self.title()),
            )
            .child({
                let tab = |id: &'static str, label: &'static str, active: bool| {
                    div()
                        .id(id)
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(4.))
                        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
                        .when(active, |d| d.bg(rgb(BG_HOVER)).font_weight(gpui::FontWeight::SEMIBOLD))
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child(label)
                };
                let assets = self.assets_tab_open;
                div()
                    .flex()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(tab("tab-layers", "Layers", !assets).on_click(cx.listener(|this, _, _, cx| {
                        this.assets_tab_open = false;
                        cx.notify();
                    })))
                    .child(tab("tab-assets", "Assets", assets).on_click(cx.listener(|this, _, _, cx| {
                        this.assets_tab_open = true;
                        cx.notify();
                    })))
            })
            .child(body)
            .into_any_element()
    }

    fn paints_section(&mut self, title: &'static str, key: &'static str, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let paints = if key == "fills" { &node.props.fills } else { &node.props.strokes };
        let id = node.id;
        let default = if key == "fills" { "#D9D9D9" } else { "#000000" };
        let add = icon_button(format!("add-{key}"), "+").on_click(cx.listener(move |this, _, _, cx| {
            let paints = {
                let e = this.engine.borrow();
                let Some(n) = e.document().get(id) else { return };
                let mut p = if key == "fills" { n.props.fills.clone() } else { n.props.strokes.clone() };
                p.push(Paint::solid(default.parse().expect("valid")));
                p
            };
            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), key: paints}]}), cx);
        }));
        let mut s = section().child(header(title).child(add));
        for (i, paint) in paints.iter().enumerate().rev() {
            let Paint::Solid { color, opacity, .. } = paint;
            let hex = color.to_string().trim_start_matches('#').to_string();
            let field = self.field(&format!("{key}:{i}"), hex, window, cx);
            let remove = icon_button(format!("rm-{key}-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                let paints = {
                    let e = this.engine.borrow();
                    let Some(n) = e.document().get(id) else { return };
                    let mut p = if key == "fills" { n.props.fills.clone() } else { n.props.strokes.clone() };
                    if i < p.len() {
                        p.remove(i);
                    }
                    p
                };
                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), key: paints}]}), cx);
            }));
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(16.)).flex_none().rounded(px(2.)).border_1().border_color(rgb(BORDER)).bg(crate::canvas::to_rgba(*color)))
                    .child(div().flex_1().min_w_0().child(field))
                    .child(div().w(px(36.)).text_color(rgb(TEXT_MUTED)).child(format!("{}%", fmt(opacity * 100.0))))
                    .child(remove),
            );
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
            s = s.child(row2(div().w(px(70.)).child(labeled("W", weight)), aligns));
        }
        s
    }

    /// Main component / instance info and actions.
    fn component_section(&mut self, n: &Node, cx: &mut Context<Self>) -> gpui::Div {
        let id = n.id;
        let (variant_of, options, current) = {
            let e = self.engine.borrow();
            let doc = e.document();
            let comp = match n.kind {
                NodeKind::Instance => n.props.component_id,
                NodeKind::Component => Some(id),
                _ => None,
            };
            let set = comp.and_then(|c| fg_api::variants::set_of(doc, c));
            let current = comp.and_then(|c| doc.get(c)).and_then(|c| fg_api::variants::parse(&c.props.name)).unwrap_or_default();
            let options = set.map(|s| fg_api::variants::options(doc, s)).unwrap_or_default();
            (set, options, current)
        };
        match n.kind {
            NodeKind::Instance if variant_of.is_some() => {
                let mut s = section().child(header("Variant"));
                for (key, values) in options {
                    let mut row = div().flex().flex_wrap().gap(px(2.)).flex_1();
                    for v in values {
                        let active = current.get(&key) == Some(&v);
                        let (k2, v2) = (key.clone(), v.clone());
                        row = row.child(
                            toggle(SharedString::from(format!("var-{key}-{v}")), "", active)
                                .child(v.clone())
                                .px(px(6.))
                                .flex_none()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut props = serde_json::Map::new();
                                    props.insert(k2.clone(), v2.clone().into());
                                    this.run(json!({"command": "set_variant", "ids": [id.to_string()], "properties": props}), cx);
                                })),
                        );
                    }
                    s = s.child(div().flex().items_center().gap(px(6.)).child(div().w(px(56.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().child(key)).child(row));
                }
                s.child(div().pt(px(6.)).child(self.instance_actions(n, cx)))
            }
            NodeKind::ComponentSet => {
                let opts = {
                    let e = self.engine.borrow();
                    fg_api::variants::options(e.document(), id)
                };
                let mut s = section().child(header("Component set"));
                for (k, vals) in opts {
                    s = s.child(div().flex().justify_between().child(div().text_color(rgb(TEXT_MUTED)).child(k)).child(div().text_color(rgb(TEXT)).child(vals.join(", "))));
                }
                s.child(toggle("set-add", "Add variant", false).on_click(cx.listener(move |this, _, _, cx| {
                    let last = this.engine.borrow().document().get(id).and_then(|s| s.children.last().copied());
                    if let Some(last) = last {
                        let w = this.engine.borrow().document().get(last).map_or(0.0, |n| n.props.width);
                        if let Some(r) = this.run(json!({"command": "duplicate_nodes", "ids": [last.to_string()], "offset_x": w + 20.0}), cx)
                            && let Some(new) = r["duplicated"][0]["id"].as_str().and_then(|s| s.parse().ok())
                        {
                            this.engine.borrow_mut().select(vec![new]);
                        }
                    }
                })))
            }
            NodeKind::Component if variant_of.is_some() => {
                let mut s = section().child(header("Variant"));
                for (k, v) in current {
                    s = s.child(div().flex().justify_between().child(div().text_color(rgb(TEXT_MUTED)).child(k)).child(div().text_color(rgb(TEXT)).child(v)));
                }
                s.child(div().text_color(rgb(TEXT_MUTED)).child("Rename as \"prop=value, …\" to change"))
            }
            NodeKind::Component => section()
                .child(header("Main component").text_color(rgb(COMPONENT)))
                .child(toggle("comp-instance", "Create instance", false).on_click(cx.listener(move |this, _, _, cx| {
                    let (x, y, parent) = {
                        let e = this.engine.borrow();
                        let c = e.document().get(id).map(|c| (c.props.x + c.props.width + 40.0, c.props.y, c.parent)).unwrap_or((0.0, 0.0, None));
                        c
                    };
                    let mut cmd = json!({"command": "create_instance", "component": id.to_string(), "x": x, "y": y});
                    if let Some(p) = parent {
                        cmd["parent"] = p.to_string().into();
                    }
                    if let Some(r) = this.run(cmd, cx)
                        && let Some(new) = r["id"].as_str().and_then(|s| s.parse().ok())
                    {
                        this.engine.borrow_mut().select(vec![new]);
                    }
                }))),
            NodeKind::Instance => section().child(self.instance_actions(n, cx)),
            _ => div(),
        }
    }

    /// Exposed component properties: values on instances, definitions on
    /// components/sets, and "expose" actions for layers inside a component.
    fn component_properties_section(&mut self, n: &Node, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        use fg_model::ComponentPropertyKind as K;
        let id = n.id;
        match n.kind {
            NodeKind::Instance => {
                let (defs, values, swap_options) = {
                    let e = self.engine.borrow();
                    let doc = e.document();
                    let defs = doc
                        .get(id)
                        .and_then(|i| i.props.component_id)
                        .and_then(|c| doc.get(fg_api::variants::set_of(doc, c).unwrap_or(c)))
                        .map(|o| o.props.component_properties.clone())
                        .unwrap_or_default();
                    let opts: Vec<(NodeId, String)> = crate::assets::list_assets(doc)
                        .into_iter()
                        .filter(|a| a.1 == NodeKind::Component)
                        .map(|a| (a.0, a.2))
                        .take(8)
                        .collect();
                    (defs, fg_api::instance_property_values(doc, id), opts)
                };
                if defs.is_empty() {
                    return div();
                }
                let mut s = section().child(header("Properties"));
                for def in defs {
                    let value = values.get(&def.name).cloned().unwrap_or_default();
                    let name = def.name.clone();
                    let control: AnyElement = match def.kind {
                        K::Text => {
                            let f = self.field(&format!("cprop:{name}"), value.as_str().unwrap_or("").to_string(), window, cx);
                            div().flex_1().child(f).into_any_element()
                        }
                        K::Boolean => {
                            let on = value.as_bool().unwrap_or(true);
                            let n2 = name.clone();
                            toggle(SharedString::from(format!("cprop-b-{name}")), if on { "On" } else { "Off" }, on)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut props = serde_json::Map::new();
                                    props.insert(n2.clone(), (!on).into());
                                    this.run(json!({"command": "set_component_properties", "ids": [id.to_string()], "properties": props}), cx);
                                }))
                                .into_any_element()
                        }
                        K::InstanceSwap => {
                            let current = value.as_str().unwrap_or("").to_string();
                            let mut row = div().flex().flex_wrap().gap(px(2.)).flex_1();
                            for (cid, cname) in &swap_options {
                                let (n2, cid) = (name.clone(), *cid);
                                row = row.child(
                                    toggle(SharedString::from(format!("cprop-s-{name}-{cid}")), "", current == cid.to_string())
                                        .child(cname.clone())
                                        .px(px(6.))
                                        .flex_none()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let mut props = serde_json::Map::new();
                                            props.insert(n2.clone(), cid.to_string().into());
                                            this.run(json!({"command": "set_component_properties", "ids": [id.to_string()], "properties": props}), cx);
                                        })),
                                );
                            }
                            row.into_any_element()
                        }
                    };
                    s = s.child(div().flex().items_center().gap(px(6.)).child(div().w(px(64.)).flex_none().truncate().text_color(rgb(TEXT_MUTED)).child(name)).child(control));
                }
                s
            }
            NodeKind::Component | NodeKind::ComponentSet if fg_api::variants::set_of(self.engine.borrow().document(), id).is_none() => {
                let defs = n.props.component_properties.clone();
                if defs.is_empty() {
                    return div();
                }
                let mut s = section().child(header("Properties"));
                for def in defs {
                    let name = def.name.clone();
                    s = s.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().truncate().text_color(rgb(TEXT)).child(def.name.clone()))
                            .child(div().text_color(rgb(TEXT_MUTED)).child(format!("{:?} · {}", def.kind, def.layer)))
                            .child(icon_button(SharedString::from(format!("cprop-rm-{name}")), "−").on_click(cx.listener(move |this, _, _, cx| {
                                this.run(json!({"command": "remove_component_property", "component": id.to_string(), "name": name.clone()}), cx);
                            }))),
                    );
                }
                s
            }
            _ => {
                // A layer inside a main component (not in an instance) can be exposed.
                let owner = {
                    let e = self.engine.borrow();
                    let doc = e.document();
                    let mut cur = n.parent;
                    let mut found = None;
                    while let Some(p) = cur {
                        match doc.get(p) {
                            Some(pn) if pn.kind == NodeKind::Instance => break,
                            Some(pn) if pn.kind == NodeKind::Component => {
                                found = Some(fg_api::variants::set_of(doc, p).unwrap_or(p));
                                break;
                            }
                            Some(pn) => cur = pn.parent,
                            None => break,
                        }
                    }
                    found
                };
                let Some(owner) = owner else { return div() };
                let layer = n.props.name.clone();
                let mut row = div().flex().gap(px(2.));
                let mut kinds = vec![("Visibility", "BOOLEAN")];
                if n.kind == NodeKind::Text {
                    kinds.insert(0, ("Text", "TEXT"));
                }
                if n.kind == NodeKind::Instance {
                    kinds.push(("Swap", "INSTANCE_SWAP"));
                }
                for (label, kind) in kinds {
                    let layer = layer.clone();
                    row = row.child(toggle(SharedString::from(format!("expose-{kind}")), label, false).on_click(cx.listener(move |this, _, _, cx| {
                        let name = if kind == "BOOLEAN" { format!("Show {}", layer.to_lowercase()) } else { layer.clone() };
                        this.run(json!({"command": "add_component_property", "component": owner.to_string(), "name": name, "type": kind, "layer": layer.clone()}), cx);
                    })));
                }
                section().child(header("Expose as property")).child(row)
            }
        }
    }

    fn instance_actions(&mut self, n: &Node, cx: &mut Context<Self>) -> gpui::Div {
        let id = n.id;
        let (main, count) = this_doc_main(self, n);
        let comp = n.props.component_id;
        div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(header(format!("Instance of {main}")).text_color(rgb(COMPONENT)))
                    .child(div().text_color(rgb(TEXT_MUTED)).child(if count == 0 { "No overrides".to_string() } else { format!("{count} overridden properties") }))
                    .child(
                        div()
                            .flex()
                            .gap(px(2.))
                            .child(toggle("inst-main", "Go to main", false).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(c) = comp
                                    && this.engine.borrow().document().get(c).is_some()
                                {
                                    let page = this.engine.borrow().document().page_of(c);
                                    if let Some(page) = page {
                                        this.engine.borrow_mut().set_page(page);
                                    }
                                    this.engine.borrow_mut().select(vec![c]);
                                    this.fit();
                                    cx.notify();
                                }
                            })))
                            .child(toggle("inst-reset", "Reset", false).on_click(cx.listener(move |this, _, _, cx| {
                                this.run(json!({"command": "reset_overrides", "ids": [id.to_string()]}), cx);
                            })))
                            .child(toggle("inst-detach", "Detach", false).on_click(cx.listener(move |this, _, _, cx| {
                                this.run(json!({"command": "detach_instance", "ids": [id.to_string()]}), cx);
                            }))),
                    )
    }

    /// Auto layout settings (frames) and sizing (any layer in or with auto layout).
    fn auto_layout_section(&mut self, n: &Node, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        use fg_model::{CounterAlign, LayoutMode, LayoutSizing, PrimaryAlign};
        let id = n.id;
        let p = &n.props;
        let parent_auto = {
            let e = self.engine.borrow();
            n.parent.and_then(|pp| e.document().get(pp)).is_some_and(|pp| pp.kind.is_frame_like() && pp.props.layout_mode != LayoutMode::None)
        };
        let is_frame = n.kind.is_frame_like();
        let auto = is_frame && p.layout_mode != LayoutMode::None;
        let mut s = section();
        let update = move |this: &mut Editor, v: serde_json::Value, cx: &mut Context<Editor>| {
            let mut u = v;
            u["id"] = id.to_string().into();
            this.run(json!({"command": "update_nodes", "updates": [u]}), cx);
        };

        if is_frame {
            let toggle_btn = if auto {
                icon_button("al-remove", "−").on_click(cx.listener(move |this, _, _, cx| update(this, json!({"layout_mode": "NONE"}), cx)))
            } else {
                icon_button("al-add", "+").on_click(cx.listener(move |this, _, _, cx| this.add_auto_layout(cx)))
            };
            s = s.child(header("Auto layout").child(toggle_btn));
        } else if parent_auto {
            s = s.child(header("Layout"));
        } else {
            return div();
        }

        if auto {
            let mut dir = div().flex().gap(px(2.));
            for (label, value, m) in [("Vertical", "VERTICAL", LayoutMode::Vertical), ("Horizontal", "HORIZONTAL", LayoutMode::Horizontal)] {
                dir = dir.child(toggle(format!("al-dir-{value}"), label, p.layout_mode == m).on_click(cx.listener(move |this, _, _, cx| update(this, json!({"layout_mode": value}), cx))));
            }
            let gap = self.field("item_spacing", fmt(p.item_spacing), window, cx);
            let pad_h = self.field("pad_h", fmt(p.padding_left), window, cx);
            let pad_v = self.field("pad_v", fmt(p.padding_top), window, cx);
            let mut primary = div().flex().gap(px(2.));
            for (label, value, a) in [("Start", "MIN", PrimaryAlign::Min), ("Center", "CENTER", PrimaryAlign::Center), ("End", "MAX", PrimaryAlign::Max), ("Between", "SPACE_BETWEEN", PrimaryAlign::SpaceBetween)] {
                primary = primary.child(toggle(format!("al-p-{value}"), label, p.primary_axis_align_items == a).on_click(cx.listener(move |this, _, _, cx| update(this, json!({"primary_axis_align_items": value}), cx))));
            }
            let mut counter = div().flex().gap(px(2.));
            for (label, value, a) in [("Start", "MIN", CounterAlign::Min), ("Center", "CENTER", CounterAlign::Center), ("End", "MAX", CounterAlign::Max)] {
                counter = counter.child(toggle(format!("al-c-{value}"), label, p.counter_axis_align_items == a).on_click(cx.listener(move |this, _, _, cx| update(this, json!({"counter_axis_align_items": value}), cx))));
            }
            s = s
                .child(dir)
                .child(row2(labeled("⇹", gap), div().flex_1()))
                .child(row2(labeled("↔", pad_h), labeled("↕", pad_v)))
                .child(div().text_color(rgb(TEXT_MUTED)).child("Distribute"))
                .child(primary)
                .child(div().text_color(rgb(TEXT_MUTED)).child("Align"))
                .child(counter);
        }

        // Sizing: HUG for auto layout frames and text, FILL inside auto layout.
        let can_hug = auto || n.kind == NodeKind::Text;
        if can_hug || parent_auto {
            for (axis, key, current) in [("W", "layout_sizing_horizontal", p.layout_sizing_horizontal), ("H", "layout_sizing_vertical", p.layout_sizing_vertical)] {
                let mut row = div().flex().gap(px(2.)).flex_1();
                for (label, value, sz) in [("Fixed", "FIXED", LayoutSizing::Fixed), ("Hug", "HUG", LayoutSizing::Hug), ("Fill", "FILL", LayoutSizing::Fill)] {
                    if (sz == LayoutSizing::Hug && !can_hug) || (sz == LayoutSizing::Fill && !parent_auto) {
                        continue;
                    }
                    row = row.child(toggle(format!("sz-{key}-{value}"), label, current == sz).on_click(cx.listener(move |this, _, _, cx| {
                        let mut v = json!({});
                        v[key] = value.into();
                        // Text hugging width = auto width; hugging height = auto height.
                        if n_kind_is_text(this, id) && value == "HUG" {
                            v["text_auto_resize"] = if key == "layout_sizing_horizontal" { "WIDTH_AND_HEIGHT".into() } else { "HEIGHT".into() };
                        }
                        update(this, v, cx);
                    })));
                }
                s = s.child(div().flex().items_center().gap(px(4.)).child(div().w(px(14.)).text_color(rgb(TEXT_MUTED)).child(axis)).child(row));
            }
        }
        s
    }

    pub(crate) fn properties_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (selection, page_info, activity) = {
            let engine = self.engine.borrow();
            let doc = engine.document();
            let sel: Vec<Node> = engine.selection().iter().filter_map(|id| doc.get(*id)).cloned().collect();
            let page = doc.get(engine.current_page()).map(|p| p.props.name.clone()).unwrap_or_default();
            let bg = fg_api::page_background(doc, engine.current_page()).to_string();
            let activity: Vec<_> = engine.activity().rev().take(8).map(|a| (a.author.clone(), a.label.clone())).collect();
            (sel, (page, bg), activity)
        };
        let mut panel = div().id("props").w(px(260.)).h_full().flex().flex_col().overflow_y_scroll().border_l_1().border_color(rgb(BORDER));

        match selection.as_slice() {
            [] => {
                let name = self.field("page_name", page_info.0, window, cx);
                panel = panel.child(
                    section()
                        .child(header("Page"))
                        .child(labeled("", name))
                        .child(div().flex().justify_between().child(div().text_color(rgb(TEXT_MUTED)).child("Background")).child(div().text_color(rgb(TEXT)).child(page_info.1))),
                );
            }
            [n] => {
                let p = &n.props;
                let id = n.id;
                let name = self.field("name", p.name.clone(), window, cx);
                let x = self.field("x", fmt(p.x), window, cx);
                let y = self.field("y", fmt(p.y), window, cx);
                let w = self.field("width", fmt(p.width), window, cx);
                let h = self.field("height", fmt(p.height), window, cx);
                let rot = self.field("rotation", format!("{}°", fmt(p.rotation)), window, cx);
                let op = self.field("opacity", format!("{}%", fmt(p.opacity * 100.0)), window, cx);
                let mut layer = section()
                    .child(header(n.kind.as_str()).child(div().text_color(rgb(TEXT_MUTED)).child(id.to_string())))
                    .child(labeled("", name))
                    .child(row2(labeled("X", x), labeled("Y", y)))
                    .child(row2(labeled("W", w), labeled("H", h)))
                    .child(row2(labeled("↻", rot), labeled("◐", op)));
                if n.kind.is_frame_like() || n.kind == NodeKind::Rectangle {
                    let r = self.field("corner_radius", fmt(p.corner_radius), window, cx);
                    let mut radius_row = row2(labeled("◜", r), div().flex_1());
                    if n.kind.is_frame_like() {
                        let clips = p.clips_content;
                        radius_row = row2(
                            div().flex_1().child(labeled("◜", self.field("corner_radius", fmt(p.corner_radius), window, cx))),
                            toggle("clip", "Clip content", clips).on_click(cx.listener(move |this, _, _, cx| {
                                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "clips_content": !clips}]}), cx);
                            })),
                        );
                    }
                    layer = layer.child(radius_row);
                }
                panel = panel.child(layer);
                panel = panel.child(self.component_section(n, cx));
                panel = panel.child(self.component_properties_section(n, window, cx));
                panel = panel.child(self.auto_layout_section(n, window, cx));

                if n.kind == NodeKind::Text {
                    let family = self.field("font_family", p.font_family.clone(), window, cx);
                    let size = self.field("font_size", fmt(p.font_size), window, cx);
                    let weight = self.field("font_weight", p.font_weight.to_string(), window, cx);
                    let lh = self.field("line_height", p.line_height.map_or("Auto".into(), fmt), window, cx);
                    let ls = self.field("letter_spacing", fmt(p.letter_spacing), window, cx);
                    let mut aligns = div().flex().gap(px(2.)).flex_1();
                    for (label, value, a) in [("Left", "LEFT", TextAlign::Left), ("Center", "CENTER", TextAlign::Center), ("Right", "RIGHT", TextAlign::Right)] {
                        aligns = aligns.child(toggle(format!("ta-{value}"), label, p.text_align == a).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "text_align": value}]}), cx);
                        })));
                    }
                    let mut sizing = div().flex().gap(px(2.)).flex_1();
                    for (label, value, a) in [
                        ("Auto width", "WIDTH_AND_HEIGHT", TextAutoResize::WidthAndHeight),
                        ("Auto height", "HEIGHT", TextAutoResize::Height),
                        ("Fixed", "NONE", TextAutoResize::None),
                    ] {
                        sizing = sizing.child(toggle(format!("tr-{value}"), label, p.text_auto_resize == a).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "text_auto_resize": value}]}), cx);
                        })));
                    }
                    panel = panel.child(
                        section()
                            .child(header("Text"))
                            .child(labeled("", family))
                            .child(row2(labeled("Aa", size), labeled("B", weight)))
                            .child(row2(labeled("↕", lh), labeled("↔", ls)))
                            .child(aligns)
                            .child(sizing),
                    );
                }
                if n.kind != NodeKind::Group {
                    panel = panel.child(self.paints_section("Fill", "fills", n, window, cx));
                    panel = panel.child(self.paints_section("Stroke", "strokes", n, window, cx));
                }
            }
            many => {
                let all_components = many.iter().all(|n| n.kind == NodeKind::Component);
                let ids: Vec<String> = many.iter().map(|n| n.id.to_string()).collect();
                let mut s = section().child(header("Selection")).child(div().text_color(rgb(TEXT_MUTED)).child(format!("{} layers", many.len())));
                if all_components {
                    s = s.child(toggle("combine-variants", "Combine as variants", false).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(r) = this.run(json!({"command": "combine_as_variants", "ids": ids}), cx)
                            && let Some(set) = r["id"].as_str().and_then(|s| s.parse().ok())
                        {
                            this.engine.borrow_mut().select(vec![set]);
                        }
                    })));
                }
                panel = panel.child(s);
            }
        }

        if !activity.is_empty() {
            let mut s = section().child(header("Activity"));
            for (author, label) in activity {
                let agent = author.starts_with("agent");
                s = s.child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().text_color(rgb(if agent { AGENT } else { TEXT_MUTED })).child(author))
                        .child(div().text_color(rgb(TEXT)).overflow_hidden().child(label)),
                );
            }
            panel = panel.child(s);
        }
        panel.into_any_element()
    }

    /// Connected agents, top-right of the canvas. Click one to see what it's doing.
    pub(crate) fn presence_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.agents.retain(|_, (seen, _)| seen.elapsed() < crate::editor::AGENT_SEEN);
        if self.agents.is_empty() {
            return None;
        }
        let mut agents: Vec<_> = self.agents.iter().map(|(n, (_, w))| (n.clone(), w.is_some_and(|w| w.elapsed() < crate::editor::AGENT_ACTIVE))).collect();
        agents.sort();
        let pills = agents.into_iter().map(|(name, working)| {
            let n = name.clone();
            div()
                .id(SharedString::from(format!("agent-{name}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(12.))
                .bg(rgb(if working { AGENT } else { BG_PANEL }))
                .border_1()
                .border_color(rgb(if working { AGENT } else { BORDER }))
                .text_color(rgb(if working { 0xffffff } else { TEXT }))
                .hover(|s| s.border_color(rgb(AGENT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.follow_agent(&n);
                    cx.notify();
                }))
                .child(div().size(px(6.)).rounded(px(3.)).bg(rgb(if working { 0xffffff } else { AGENT })))
                .child(name)
                .child(div().text_color(rgb(if working { 0xffffff } else { TEXT_MUTED })).child(if working { "editing" } else { "connected" }))
        });
        Some(div().absolute().top(px(12.)).right(px(12.)).flex().gap(px(6.)).occlude().children(pills).into_any_element())
    }

    pub(crate) fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let buttons = Tool::ALL.into_iter().map(|t| {
            let active = self.tool == t;
            div()
                .id(SharedString::from(t.label()))
                .flex()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded(px(5.))
                .when(active, |d| d.bg(rgb(ACCENT)))
                .when(!active, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.stop_text_edit(window, cx);
                    this.set_tool(t);
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
                .child(svg().size(px(18.)).data(t.icon().as_bytes()).text_color(rgb(if active { 0xffffff } else { TEXT })))
        });
        div()
            .absolute()
            .bottom(px(16.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_md()
                    .occlude()
                    .children(buttons),
            )
            .into_any_element()
    }
}
