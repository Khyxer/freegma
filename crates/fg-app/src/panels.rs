//! Side panels and the floating toolbar.

use crate::editor::{Editor, fmt};
use crate::theme::*;
use crate::widgets::*;
use crate::tools::Tool;
use fg_model::{Node, NodeId, NodeKind, TextAlign, TextAutoResize};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px, rgb, svg};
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

pub(crate) fn kind_glyph(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Frame => "#",
        NodeKind::Component => "❖",
        NodeKind::Instance => "◇",
        NodeKind::ComponentSet => "◈",
        NodeKind::Group => "◫",
        NodeKind::Rectangle => "□",
        NodeKind::Ellipse => "○",
        NodeKind::Vector => "✎",
        NodeKind::BooleanOperation => "◩",
        NodeKind::Text => "T",
        NodeKind::Page | NodeKind::Document => "",
    }
}

impl Editor {
    pub(crate) fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".to_string(), |s| s.to_string_lossy().to_string());
        let dirty = self.engine.borrow().document().version() != self.saved_version;
        if dirty { format!("{name} •") } else { name }
    }

    /// Align and distribute buttons (top of the properties panel, like Figma).
    fn align_bar(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::actions::Action;
        use crate::tools::*;
        let buttons = [
            (Action::AlignLeft, ICON_ALIGN_LEFT),
            (Action::AlignHCenter, ICON_ALIGN_HCENTER),
            (Action::AlignRight, ICON_ALIGN_RIGHT),
            (Action::AlignTop, ICON_ALIGN_TOP),
            (Action::AlignVCenter, ICON_ALIGN_VCENTER),
            (Action::AlignBottom, ICON_ALIGN_BOTTOM),
            (Action::DistributeH, ICON_DISTRIBUTE_H),
            (Action::DistributeV, ICON_DISTRIBUTE_V),
        ];
        let mut row = div().flex().items_center().justify_between().px(px(12.)).py(px(8.)).border_b_1().border_color(rgb(BORDER));
        for (i, (action, icon)) in buttons.into_iter().enumerate() {
            let enabled = self.action_available(action);
            let tip = match action.shortcut_label() {
                Some(k) => format!("{} ({k})", action.label()),
                None => action.label().to_string(),
            };
            let button = svg_button(format!("align-{i}"), icon)
                .size(px(24.))
                .when(!enabled, |d| d.opacity(0.35))
                .tooltip(move |_, cx| cx.new(|_| Tooltip(tip.clone().into())).into())
                .when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| this.perform(action, window, cx))));
            row = row.child(button);
            if i == 5 {
                row = row.child(div().w(px(1.)).h(px(16.)).bg(rgb(BORDER)));
            }
        }
        row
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
        for row in self.auto_layout_extras(n, auto, parent_auto, window, cx) {
            s = s.child(row);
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
        if !selection.is_empty() {
            panel = panel.child(self.align_bar(cx));
        }

        match selection.as_slice() {
            [] => {
                let name = self.field("page_name", page_info.0, window, cx);
                panel = panel.child(
                    section()
                        .child(header("Page"))
                        .child(labeled("", name))
                        .child(div().flex().justify_between().child(div().text_color(rgb(TEXT_MUTED)).child("Background")).child(div().text_color(rgb(TEXT)).child(page_info.1))),
                );
                let page = {
                    let e = self.engine.borrow();
                    e.document().get(e.current_page()).cloned()
                };
                if let Some(page) = page {
                    panel = panel.children(self.modes_section(&page, cx));
                }
                panel = panel.children(self.local_assets_sections(window, cx));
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
                    .child(row2(labeled("↻", rot), labeled("◐", op)))
                    .child(self.blend_row(n, cx));
                if n.kind.is_frame_like() || n.kind == NodeKind::Rectangle {
                    let radii = p.corner_radii();
                    let mixed = radii.iter().any(|r| *r != radii[0]);
                    // Per-corner fields: on request, or whenever the corners differ.
                    let expanded = self.corners_expanded || mixed;
                    let radius = self.field("corner_radius", if mixed { "Mixed".into() } else { fmt(radii[0]) }, window, cx);
                    let corners = svg_button("corners", crate::tools::ICON_CORNERS)
                        .when(expanded, |d| d.bg(rgb(BG_HOVER)))
                        .tooltip(|_, cx| cx.new(|_| Tooltip("Independent corners".into())).into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.corners_expanded = !this.corners_expanded;
                            cx.notify();
                        }));
                    let left = div().flex().flex_1().min_w_0().items_center().gap(px(4.)).child(labeled("◜", radius)).child(corners);
                    let right = if n.kind.is_frame_like() {
                        let clips = p.clips_content;
                        toggle("clip", "Clip content", clips)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "clips_content": !clips}]}), cx);
                            }))
                            .into_any_element()
                    } else {
                        div().flex_1().into_any_element()
                    };
                    layer = layer.child(row2(left, right));
                    if expanded {
                        let [tl, tr, br, bl] = radii;
                        let tl = self.field("top_left_radius", fmt(tl), window, cx);
                        let tr = self.field("top_right_radius", fmt(tr), window, cx);
                        let bl = self.field("bottom_left_radius", fmt(bl), window, cx);
                        let br = self.field("bottom_right_radius", fmt(br), window, cx);
                        layer = layer.child(row2(labeled("◜", tl), labeled("◝", tr))).child(row2(labeled("◟", bl), labeled("◞", br)));
                    }
                }
                panel = panel.child(layer);
                panel = panel.child(self.component_section(n, cx));
                panel = panel.child(self.component_properties_section(n, window, cx));
                panel = panel.child(self.auto_layout_section(n, window, cx));
                panel = panel.children(self.constraints_section(n, cx));
                panel = panel.children(self.layout_grids_section(n, window, cx));
                if Self::can_set_modes(n) {
                    panel = panel.children(self.modes_section(n, cx));
                }
                if n.kind == NodeKind::BooleanOperation {
                    let mut ops = div().flex().gap(px(2.)).flex_1();
                    for op in ["UNION", "SUBTRACT", "INTERSECT", "EXCLUDE"] {
                        let active = serde_json::to_value(n.props.boolean_operation).ok().and_then(|v| v.as_str().map(String::from)).as_deref() == Some(op);
                        let label = match op { "UNION" => "Union", "SUBTRACT" => "Subtract", "INTERSECT" => "Intersect", _ => "Exclude" };
                        ops = ops.child(toggle(format!("bool-{op}"), label, active).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "boolean_operation": op}]}), cx);
                        })));
                    }
                    panel = panel.child(section().child(header("Boolean")).child(ops));
                }
                if n.props.is_mask {
                    panel = panel.child(section().child(header("Mask").child(
                        toggle("unmask", "Release mask", false).flex_none().px(px(6.)).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "is_mask": false}]}), cx);
                        })),
                    )));
                }

                if n.kind == NodeKind::Text {
                    let st = self.shown_text_style(cx).unwrap_or_default();
                    let mixed = |v: Option<String>| v.unwrap_or_else(|| "Mixed".into());
                    let family = self.font_family_picker(st.font_family.clone(), window, cx);
                    let style = self.font_style_dropdown(st.font_family.as_deref(), cx);
                    let size = self.field("font_size", mixed(st.font_size.map(fmt)), window, cx);
                    let lh = self.field("line_height", mixed(st.line_height.map(|h| h.map_or("Auto".into(), fmt))), window, cx);
                    let ls = self.field("letter_spacing", mixed(st.letter_spacing.map(fmt)), window, cx);
                    let ps = self.field("paragraph_spacing", fmt(p.paragraph_spacing), window, cx);
                    let pi = self.field("paragraph_indent", fmt(p.paragraph_indent), window, cx);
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
                    // Decoration and case, like Figma's "Type details".
                    let mut deco = div().flex().gap(px(2.)).flex_1();
                    for (label, value, d) in [
                        ("None", "NONE", fg_model::TextDecoration::None),
                        ("Underline", "UNDERLINE", fg_model::TextDecoration::Underline),
                        ("Strike", "STRIKETHROUGH", fg_model::TextDecoration::Strikethrough),
                    ] {
                        deco = deco.child(toggle(format!("td-{value}"), label, st.text_decoration == Some(d)).on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_text_style(json!({"text_decoration": value}), cx);
                        })));
                    }
                    let mut case = div().flex().gap(px(2.)).flex_1();
                    for (label, value, c) in [
                        ("–", "ORIGINAL", fg_model::TextCase::Original),
                        ("AG", "UPPER", fg_model::TextCase::Upper),
                        ("ag", "LOWER", fg_model::TextCase::Lower),
                        ("Ag", "TITLE", fg_model::TextCase::Title),
                    ] {
                        case = case.child(toggle(format!("tc-{value}"), label, st.text_case == Some(c)).on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_text_style(json!({"text_case": value}), cx);
                        })));
                    }
                    let picker = self.style_picker(crate::styles_ui::Slot::Text, n, cx);
                    let mut text = section().child(header("Text").child(picker));
                    // A text style stands for the font properties (like Figma).
                    text = match self.applied_style_row(crate::styles_ui::Slot::Text, n, window, cx) {
                        Some(row) => text.child(row),
                        None => text
                            .child(family)
                            .child(row2(style, labeled("Aa", size)))
                            .child(row2(labeled("↕", lh), labeled("↔", ls)))
                            .child(row2(labeled("¶", ps), labeled("⇥", pi))),
                    };
                    panel = panel.child(
                        text.child(aligns)
                            .child(sizing)
                            .child(deco)
                            .child(case),
                    );
                }
                if n.kind != NodeKind::Group {
                    // While editing text, the Fill section shows the selected characters' fills.
                    let fill_node = self.range_fills(n.id, cx).map(|fills| {
                        let mut v = n.clone();
                        v.props.fills = fills;
                        v
                    });
                    panel = panel.child(self.paints_section("Fill", "fills", fill_node.as_ref().unwrap_or(n), window, cx));
                    panel = panel.child(self.paints_section("Stroke", "strokes", n, window, cx));
                }
                panel = panel.child(self.effects_section(n, window, cx));
                panel = panel.children(self.bindings_section(n, cx));
            }
            many => {
                let all_components = many.iter().all(|n| n.kind == NodeKind::Component);
                let ids: Vec<String> = many.iter().map(|n| n.id.to_string()).collect();
                let mut s = section().child(header("Selection")).child(div().text_color(rgb(TEXT_MUTED)).child(format!("{} layers", many.len())));
                let same_parent = many.iter().all(|n| n.parent == many[0].parent);
                if same_parent {
                    let mut ops = div().flex().gap(px(2.));
                    for op in ["UNION", "SUBTRACT", "INTERSECT", "EXCLUDE"] {
                        let label = match op { "UNION" => "Union", "SUBTRACT" => "Subtract", "INTERSECT" => "Intersect", _ => "Exclude" };
                        let ids = ids.clone();
                        ops = ops.child(toggle(format!("mk-bool-{op}"), label, false).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(json!({"command": "boolean_operation", "ids": ids, "operation": op}), cx);
                        })));
                    }
                    s = s.child(ops);
                }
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

        panel = panel.child(self.code_section(cx));
        panel = panel.child(self.export_section(cx));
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
                    this.switch_tool(t, cx);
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
