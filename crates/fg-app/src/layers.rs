//! Left panel: pages and the layer tree. Rename (double-click or Ctrl+R),
//! show/hide, lock, collapse, and drag layers to reorder them, put them in
//! another container or move them to another page (they keep their place on
//! the page, like Figma).

use crate::editor::Editor;
use crate::panels::kind_glyph;
use crate::theme::*;
use crate::tools::{ICON_EYE, ICON_EYE_OFF, ICON_LOCK, ICON_UNLOCK};
use crate::widgets::*;
use fg_model::{Document, NodeId, NodeKind};
use gpui::{AnyElement, Context, DragMoveEvent, Render, SharedString, Window, div, prelude::*, px, rgb, uniform_list};
use serde_json::json;

/// Pixels per tick (16 ms) the list scrolls while dragging at its very edge.
const AUTOSCROLL_SPEED: f32 = 10.;
/// Distance from the list's top/bottom where dragging starts scrolling it.
const AUTOSCROLL_EDGE: f32 = 32.;

/// -1 (up), 1 (down) or 0 for a drag at `y` over a list spanning `top..top+height`.
pub(crate) fn autoscroll_dir(y: f32, top: f32, height: f32, inside: bool) -> i8 {
    if !inside {
        return 0;
    }
    if y < top + AUTOSCROLL_EDGE {
        -1
    } else if y > top + height - AUTOSCROLL_EDGE {
        1
    } else {
        0
    }
}

/// Height of a layer row.
const ROW: f32 = 28.;

/// Layers being dragged in the panel.
#[derive(Clone)]
pub(crate) struct LayerDrag {
    pub ids: Vec<NodeId>,
    label: SharedString,
}

/// A page being dragged in the pages list.
#[derive(Clone)]
pub(crate) struct PageDrag {
    id: NodeId,
    label: SharedString,
}

/// Index (among the other pages) where `moving` lands when dropped above or
/// below `target`. None when dropped on itself.
pub(crate) fn page_drop_index(pages: &[NodeId], moving: NodeId, target: NodeId, below: bool) -> Option<usize> {
    if moving == target {
        return None;
    }
    let others: Vec<NodeId> = pages.iter().copied().filter(|p| *p != moving).collect();
    let pos = others.iter().position(|p| *p == target)?;
    Some(pos + usize::from(below))
}

/// Where a drop lands relative to the row under the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropZone {
    Above,
    Inside,
    Below,
}

/// What follows the mouse while dragging layers.
struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .child(self.label.clone())
    }
}

/// Containers a layer can be dropped into from the panel. Instances can't take
/// new layers; component sets only take components (the engine checks).
fn accepts_children(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Frame | NodeKind::Component | NodeKind::Group | NodeKind::BooleanOperation | NodeKind::ComponentSet)
}

/// Stacking position of a node: child indices from the page down. Comparing
/// two of them orders layers bottom to top.
fn z_path(doc: &Document, id: NodeId) -> Vec<usize> {
    let mut path = vec![];
    let mut cur = id;
    while let Some(parent) = doc.get(cur).and_then(|n| n.parent) {
        let Some(p) = doc.get(parent) else { break };
        path.push(p.children.iter().position(|c| *c == cur).unwrap_or(0));
        if p.kind == NodeKind::Page {
            break;
        }
        cur = parent;
    }
    path.reverse();
    path
}

/// Parent and index (among the parent's other children) for dropping `moving`
/// on `target`, or None when it can't go there (onto itself or inside itself).
pub(crate) fn drop_destination(doc: &Document, moving: &[NodeId], target: NodeId, zone: DropZone) -> Option<(NodeId, Option<usize>)> {
    if moving.iter().any(|m| doc.is_ancestor(*m, target)) {
        return None;
    }
    let t = doc.get(target)?;
    if zone == DropZone::Inside && accepts_children(t.kind) {
        return Some((target, None));
    }
    let parent = t.parent?;
    let others: Vec<NodeId> = doc.get(parent)?.children.iter().copied().filter(|c| !moving.contains(c)).collect();
    let pos = others.iter().position(|c| *c == target)?;
    // The panel lists the top-most layer first: "above" is higher in the stack.
    Some((parent, Some(if zone == DropZone::Below { pos } else { pos + 1 })))
}

impl Editor {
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

    /// Starts renaming a layer or page in the left panel.
    pub(crate) fn start_rename(&mut self, id: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.engine.borrow().document().get(id).map(|n| n.props.name.clone()) else { return };
        self.stop_text_edit(window, cx);
        self.assets_tab_open = false;
        self.renaming = Some(id);
        let field = self.field("rename", name, window, cx);
        field.update(cx, |f, cx| f.focus_select_all(window, cx));
        cx.notify();
    }

    /// Drops dragged layers on a row.
    fn drop_layers(&mut self, ids: &[NodeId], target: NodeId, zone: DropZone, cx: &mut Context<Self>) {
        let (dest, mut ids) = {
            let e = self.engine.borrow();
            let doc = e.document();
            let mut ids: Vec<NodeId> = ids.iter().copied().filter(|id| doc.get(*id).is_some()).collect();
            ids.sort_by_cached_key(|id| z_path(doc, *id));
            (drop_destination(doc, &ids, target, zone), ids)
        };
        let Some((parent, index)) = dest else { return };
        ids.dedup();
        let ids_s: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        let mut cmd = json!({"command": "move_nodes", "ids": ids_s, "parent": parent.to_string(), "keep_position": true});
        if let Some(i) = index {
            cmd["index"] = i.into();
        }
        if self.run(cmd, cx).is_some() {
            self.engine.borrow_mut().select(ids);
        }
    }

    /// Drops dragged layers on a page row: they move to that page, on top.
    fn drop_on_page(&mut self, ids: &[NodeId], page: NodeId, cx: &mut Context<Self>) {
        let ids: Vec<String> = {
            let e = self.engine.borrow();
            let doc = e.document();
            let mut ids: Vec<NodeId> = ids.iter().copied().filter(|id| doc.get(*id).is_some() && doc.page_of(*id) != Some(page)).collect();
            ids.sort_by_cached_key(|id| z_path(doc, *id));
            ids.iter().map(|i| i.to_string()).collect()
        };
        if ids.is_empty() {
            return;
        }
        let n = ids.len();
        if self.run(json!({"command": "move_nodes", "ids": ids, "parent": page.to_string(), "keep_position": true}), cx).is_some() {
            let name = self.engine.borrow().document().get(page).map(|p| p.props.name.clone()).unwrap_or_default();
            self.set_status(format!("Moved {n} layer{} to {name}", if n == 1 { "" } else { "s" }));
        }
    }

    /// Adds a page after the last one and shows it.
    fn add_page(&mut self, cx: &mut Context<Self>) {
        let n = self.engine.borrow().document().pages().len() + 1;
        if self.run(json!({"command": "create_page", "name": format!("Page {n}")}), cx).is_some() {
            self.needs_fit = true;
        }
    }

    /// Name label, or the rename field when this row is being renamed.
    fn name_cell(&mut self, id: NodeId, name: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.renaming == Some(id) {
            let field = self.field("rename", name.to_string(), window, cx);
            div().flex_1().min_w_0().child(field).into_any_element()
        } else {
            div().flex_1().min_w_0().truncate().child(SharedString::from(name.to_string())).into_any_element()
        }
    }

    fn render_layer_rows(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        let rows = self.layer_rows.clone();
        let dragging = cx.has_active_drag();
        let items: Vec<_> = {
            let engine = self.engine.borrow();
            let doc = engine.document();
            let selection = engine.selection().to_vec();
            rows[range.start.min(rows.len())..range.end.min(rows.len())]
                .iter()
                .filter_map(|&(depth, id, has_children)| {
                    let n = doc.get(id)?;
                    let selected = selection.contains(&id);
                    // Dragging a selected row drags the whole selection.
                    let drag_ids = if selected { selection.clone() } else { vec![id] };
                    let label: SharedString = if drag_ids.len() > 1 { format!("{} layers", drag_ids.len()).into() } else { n.props.name.clone().into() };
                    Some((depth, id, has_children, n.kind, n.props.name.clone(), !n.props.visible, n.props.locked, n.props.is_mask, selected, LayerDrag { ids: drag_ids, label }))
                })
                .collect()
        };
        items
            .into_iter()
            .map(|(depth, id, has_children, kind, name, hidden, locked, is_mask, selected, drag)| {
                let collapsed = self.collapsed.contains(&id);
                let component = matches!(kind, NodeKind::Component | NodeKind::Instance | NodeKind::ComponentSet);
                let drop = if dragging { self.layer_drop.filter(|(t, _)| *t == id).map(|d| d.1) } else { None };
                let indent = 8. + depth as f32 * 14.;
                let name_cell = self.name_cell(id, &name, window, cx);
                let mut row = div()
                    .id(SharedString::from(format!("layer-{id}")))
                    .group("layer")
                    .relative()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(indent))
                    .pr(px(8.))
                    .h(px(ROW))
                    .text_color(rgb(if hidden { TEXT_MUTED } else if component { COMPONENT } else { TEXT }))
                    .when(selected, |d| d.bg(rgb(BG_SELECTED)))
                    .when(!selected && !dragging, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() >= 2 {
                            return this.start_rename(id, window, cx);
                        }
                        this.stop_text_edit(window, cx);
                        let m = ev.modifiers();
                        let mut sel = this.engine.borrow().selection().to_vec();
                        if m.shift {
                            // Every visible row between the last clicked one and this.
                            let anchor = this.layer_anchor.or(sel.first().copied()).unwrap_or(id);
                            sel = crate::nav::range_between(&this.layer_rows, anchor, id);
                        } else if m.control || m.platform {
                            this.layer_anchor = Some(id);
                            if let Some(i) = sel.iter().position(|s| *s == id) {
                                sel.remove(i);
                            } else {
                                sel.push(id);
                            }
                        } else {
                            this.layer_anchor = Some(id);
                            sel = vec![id];
                        }
                        this.engine.borrow_mut().select(sel);
                        cx.notify();
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        if !this.engine.borrow().selection().contains(&id) {
                            this.engine.borrow_mut().select(vec![id]);
                        }
                        this.open_context_menu(ev.position, crate::context_menu::selection_menu(), cx);
                    }))
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview { label: d.label.clone() }))
                    .on_drag_move::<LayerDrag>(cx.listener(move |this, ev: &DragMoveEvent<LayerDrag>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let rel = f32::from(ev.event.position.y - ev.bounds.origin.y) / f32::from(ev.bounds.size.height);
                        let zone = if accepts_children(kind) {
                            if rel < 0.25 { DropZone::Above } else if rel > 0.75 { DropZone::Below } else { DropZone::Inside }
                        } else if rel < 0.5 {
                            DropZone::Above
                        } else {
                            DropZone::Below
                        };
                        if this.layer_drop != Some((id, zone)) {
                            this.layer_drop = Some((id, zone));
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &LayerDrag, _, cx| {
                        let zone = this.layer_drop.filter(|(t, _)| *t == id).map_or(DropZone::Above, |z| z.1);
                        this.layer_drop = None;
                        this.drop_layers(&d.ids, id, zone, cx);
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("fold-{id}")))
                            .w(px(12.))
                            .text_color(rgb(TEXT_MUTED))
                            .when(has_children, |d| {
                                d.child(if collapsed { "▸" } else { "▾" }).on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    let collapse = !this.collapsed.contains(&id);
                                    // Alt applies it to everything nested inside too.
                                    let targets: Vec<NodeId> = if ev.modifiers().alt {
                                        let e = this.engine.borrow();
                                        let doc = e.document();
                                        doc.descendants(id).into_iter().filter(|d| doc.get(*d).is_some_and(|n| !n.children.is_empty())).collect()
                                    } else {
                                        vec![id]
                                    };
                                    for t in targets {
                                        if collapse {
                                            this.collapsed.insert(t);
                                        } else {
                                            this.collapsed.remove(&t);
                                        }
                                    }
                                    this.collapse_gen += 1;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(div().w(px(14.)).text_color(rgb(if component { COMPONENT } else { TEXT_MUTED })).child(if is_mask { "◐" } else { kind_glyph(kind) }))
                    .child(name_cell)
                    .child(
                        svg_button(format!("lock-{id}"), if locked { ICON_LOCK } else { ICON_UNLOCK })
                            .when(!locked, |d| d.invisible().group_hover("layer", |s| s.visible()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "locked": !locked}]}), cx);
                            })),
                    )
                    .child(
                        svg_button(format!("vis-{id}"), if hidden { ICON_EYE_OFF } else { ICON_EYE })
                            .when(!hidden, |d| d.invisible().group_hover("layer", |s| s.visible()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "visible": hidden}]}), cx);
                            })),
                    );
                // Drop indicator: a line above/below the row, or a frame around a container.
                row = match drop {
                    Some(DropZone::Inside) => row.border_1().border_color(rgb(ACCENT)),
                    Some(zone) => row.child(
                        div()
                            .absolute()
                            .left(px(indent))
                            .right_0()
                            .h(px(2.))
                            .bg(rgb(ACCENT))
                            .when(zone == DropZone::Above, |d| d.top_0())
                            .when(zone == DropZone::Below, |d| d.bottom_0()),
                    ),
                    None => row,
                };
                row
            })
            .collect()
    }

    fn page_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dragging = cx.has_active_drag();
        let order: Vec<NodeId> = self.engine.borrow().document().pages().to_vec();
        let pages: Vec<(NodeId, String, bool)> = {
            let engine = self.engine.borrow();
            let doc = engine.document();
            doc.pages().iter().map(|p| (*p, doc.get(*p).map(|n| n.props.name.clone()).unwrap_or_default(), *p == engine.current_page())).collect()
        };
        pages
            .into_iter()
            .map(|(id, name, current)| {
                let name_cell = self.name_cell(id, &name, window, cx);
                let drop = if dragging { self.layer_drop.filter(|(t, _)| *t == id).map(|d| d.1) } else { None };
                let order = order.clone();
                let drag = PageDrag { id, label: name.clone().into() };
                div()
                    .id(SharedString::from(format!("page-{id}")))
                    .relative()
                    .flex()
                    .items_center()
                    .h(px(26.))
                    .px(px(16.))
                    .text_color(rgb(if current { TEXT } else { TEXT_MUTED }))
                    .when(current, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .drag_over::<LayerDrag>(|s, _, _, _| s.bg(rgb(BG_SELECTED)))
                    .on_drop(cx.listener(move |this, d: &LayerDrag, _, cx| this.drop_on_page(&d.ids, id, cx)))
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview { label: d.label.clone() }))
                    .on_drag_move::<PageDrag>(cx.listener(move |this, ev: &DragMoveEvent<PageDrag>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let rel = f32::from(ev.event.position.y - ev.bounds.origin.y) / f32::from(ev.bounds.size.height);
                        let zone = if rel < 0.5 { DropZone::Above } else { DropZone::Below };
                        if this.layer_drop != Some((id, zone)) {
                            this.layer_drop = Some((id, zone));
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &PageDrag, _, cx| {
                        let below = this.layer_drop.filter(|(t, _)| *t == id).is_some_and(|z| z.1 == DropZone::Below);
                        this.layer_drop = None;
                        if let Some(index) = page_drop_index(&order, d.id, id, below) {
                            this.run(json!({"command": "move_nodes", "ids": [d.id.to_string()], "parent": NodeId::ROOT.to_string(), "index": index}), cx);
                        }
                    }))
                    .when_some(drop, |row, zone| {
                        row.child(
                            div()
                                .absolute()
                                .left(px(8.))
                                .right(px(8.))
                                .h(px(2.))
                                .bg(rgb(ACCENT))
                                .when(zone == DropZone::Above, |d| d.top_0())
                                .when(zone != DropZone::Above, |d| d.bottom_0()),
                        )
                    })
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        this.open_context_menu(ev.position, crate::context_menu::page_menu(id), cx);
                    }))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() >= 2 {
                            return this.start_rename(id, window, cx);
                        }
                        this.stop_text_edit(window, cx);
                        if this.engine.borrow().current_page() != id {
                            this.vector_edit = None;
                            this.engine.borrow_mut().set_page(id);
                            this.needs_fit = true;
                        }
                        cx.notify();
                    }))
                    .child(name_cell)
                    .into_any_element()
            })
            .collect()
    }

    /// Starts or stops scrolling the layer list while a drag is held near its edge.
    fn set_autoscroll(&mut self, dir: i8, cx: &mut Context<Self>) {
        let was = self.autoscroll;
        self.autoscroll = dir;
        if dir == 0 || was != 0 {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let keep = this
                    .update(cx, |e, cx| {
                        if e.autoscroll == 0 || !cx.has_active_drag() {
                            e.autoscroll = 0;
                            return false;
                        }
                        let handle = e.layer_scroll.0.borrow().base_handle.clone();
                        let mut off = handle.offset();
                        let max = f32::from(handle.max_offset().y);
                        let y = (f32::from(off.y) - e.autoscroll as f32 * AUTOSCROLL_SPEED).clamp(-max.max(0.), 0.);
                        off.y = px(y);
                        handle.set_offset(off);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Brings the first selected layer into view when the selection changed
    /// somewhere else (the canvas, a shortcut, an agent).
    fn scroll_selection_into_view(&mut self) {
        let sel = self.engine.borrow().selection().to_vec();
        if sel == self.scrolled_to {
            return;
        }
        if let Some(i) = self.layer_rows.iter().position(|r| sel.contains(&r.1)) {
            self.layer_scroll.scroll_to_item(i, gpui::ScrollStrategy::Nearest);
        }
        self.scrolled_to = sel;
    }

    /// File menu button (top of the panel): new, open, recent, save, export.
    fn file_menu_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("file-menu")
            .px(px(8.))
            .py(px(2.))
            .rounded(px(4.))
            .text_size(px(11.))
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(BG_HOVER)).text_color(rgb(TEXT)))
            .child("File")
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                let at = ev.position();
                let entries = crate::context_menu::file_menu(this.recent.len());
                this.open_context_menu(at, entries, cx);
            }))
            .into_any_element()
    }

    pub(crate) fn layers_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_layer_rows();
        self.scroll_selection_into_view();
        let count = self.layer_rows.len();
        let body: AnyElement = if self.assets_tab_open {
            self.assets_tab(window, cx)
        } else {
            let page_rows = self.page_rows(window, cx);
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pr(px(10.))
                        .child(section_title("Pages"))
                        .child(icon_button("add-page", "+").on_click(cx.listener(|this, _, _, cx| this.add_page(cx)))),
                )
                .child(div().flex().flex_col().pb(px(8.)).border_b_1().border_color(rgb(BORDER)).children(page_rows))
                .child(section_title("Layers"))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .on_drag_move::<LayerDrag>(cx.listener(|this, ev: &DragMoveEvent<LayerDrag>, _, cx| {
                            let dir = autoscroll_dir(f32::from(ev.event.position.y), f32::from(ev.bounds.origin.y), f32::from(ev.bounds.size.height), ev.bounds.contains(&ev.event.position));
                            this.set_autoscroll(dir, cx);
                        }))
                        .on_drop(cx.listener(|this, _: &LayerDrag, _, _| this.autoscroll = 0))
                        .child(
                            uniform_list("layers", count, cx.processor(|this, range, window, cx| this.render_layer_rows(range, window, cx)))
                                .track_scroll(&self.layer_scroll)
                                .size_full(),
                        ),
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
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(16.))
                    .pr(px(8.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .text_color(rgb(TEXT))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(13.))
                    .child(self.title())
                    .child(self.file_menu_button(cx)),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use fg_api::Engine;

    fn engine() -> Engine {
        let mut e = Engine::new(Document::new(1));
        e.execute(
            serde_json::from_value(json!({"command": "create_nodes", "nodes": [
                {"type": "RECTANGLE", "name": "a"},
                {"type": "FRAME", "name": "F", "children": [{"type": "RECTANGLE", "name": "inner"}]},
                {"type": "RECTANGLE", "name": "c"},
            ]}))
            .unwrap(),
            "test",
        )
        .unwrap();
        e
    }

    #[test]
    fn page_reorder_and_autoscroll() {
        let p: Vec<NodeId> = (1..=4).map(|n| NodeId::new(1, n)).collect();
        // Move page 1 below page 3 → index 2 among the others (2,3,4).
        assert_eq!(page_drop_index(&p, p[0], p[2], true), Some(2));
        assert_eq!(page_drop_index(&p, p[3], p[0], false), Some(0));
        assert_eq!(page_drop_index(&p, p[1], p[1], true), None);
        assert_eq!(autoscroll_dir(5., 0., 400., true), -1);
        assert_eq!(autoscroll_dir(395., 0., 400., true), 1);
        assert_eq!(autoscroll_dir(200., 0., 400., true), 0);
        assert_eq!(autoscroll_dir(5., 0., 400., false), 0);
    }

    #[test]
    fn pages_duplicate_and_reorder_through_the_engine() {
        let mut e = engine();
        for n in ["P2", "P3"] {
            e.execute(serde_json::from_value(json!({"command": "create_page", "name": n})).unwrap(), "t").unwrap();
        }
        let pages = e.document().pages().to_vec();
        // Drag the third page to the top.
        let idx = page_drop_index(&pages, pages[2], pages[0], false).unwrap();
        e.execute(serde_json::from_value(json!({"command": "move_nodes", "ids": [pages[2].to_string()], "parent": NodeId::ROOT.to_string(), "index": idx})).unwrap(), "t").unwrap();
        assert_eq!(e.document().pages(), &[pages[2], pages[0], pages[1]]);
        // Duplicate the first page (it has layers): copy right after it, shown, ids fresh.
        let r = e.execute(serde_json::from_value(json!({"command": "duplicate_nodes", "ids": [pages[0].to_string()]})).unwrap(), "t").unwrap();
        let copy: NodeId = r.json().unwrap()["duplicated"][0]["id"].as_str().unwrap().parse().unwrap();
        let doc = e.document();
        assert_eq!(doc.pages().len(), 4);
        assert_eq!(doc.pages()[2], copy, "right after the original");
        assert_eq!(doc.get(copy).unwrap().props.name, "Page 1 copy");
        assert_eq!(e.current_page(), copy);
        assert_eq!(doc.get(copy).unwrap().children.len(), 3, "its layers came along");
        assert!(doc.get(copy).unwrap().children.iter().all(|c| !doc.get(pages[0]).unwrap().children.contains(c)));
    }

    #[test]
    fn drop_destinations() {
        let e = engine();
        let doc = e.document();
        let (page, a, f, inner, c): (NodeId, NodeId, NodeId, NodeId, NodeId) =
            ("1:1".parse().unwrap(), "1:2".parse().unwrap(), "1:3".parse().unwrap(), "1:4".parse().unwrap(), "1:5".parse().unwrap());
        // Page children (bottom to top): a, F, c. Moving c above a → between a and F.
        assert_eq!(drop_destination(doc, &[c], a, DropZone::Above), Some((page, Some(1))));
        assert_eq!(drop_destination(doc, &[c], a, DropZone::Below), Some((page, Some(0))));
        assert_eq!(drop_destination(doc, &[a], f, DropZone::Inside), Some((f, None)));
        // Rectangles take no children: "inside" means above.
        assert_eq!(drop_destination(doc, &[a], c, DropZone::Inside), Some((page, Some(2))));
        assert_eq!(drop_destination(doc, &[c], inner, DropZone::Below), Some((f, Some(0))));
        // Not into itself or its own children.
        assert_eq!(drop_destination(doc, &[f], inner, DropZone::Above), None);
        assert_eq!(drop_destination(doc, &[f], f, DropZone::Inside), None);
        assert!(z_path(doc, a) < z_path(doc, inner) && z_path(doc, inner) < z_path(doc, c));
    }
}
