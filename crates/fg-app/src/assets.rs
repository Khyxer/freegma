//! Assets panel: the document's components and component sets, with
//! thumbnails. Click places an instance at the center of the view; drag drops
//! it where you release.

use crate::editor::Editor;
use crate::theme::*;
use fg_model::{Document, NodeId, NodeKind};
use fg_render::{Camera, cpu::CpuRenderer};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Pixels, Point, Render, RenderImage, SharedString, Styled, Window, div, img, prelude::*, px, rgb};
use serde_json::json;
use std::sync::Arc;

const THUMB_W: u32 = 96;
const THUMB_H: u32 = 64;
/// Thumbnails rendered per frame at most (keeps the UI responsive).
const THUMBS_PER_FRAME: usize = 6;

/// Payload of an asset being dragged onto the canvas.
#[derive(Clone)]
pub struct AssetDrag {
    pub component: NodeId,
    pub name: SharedString,
}

/// What follows the cursor while dragging an asset.
pub struct AssetDragPreview(SharedString);

impl Render for AssetDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(rgb(COMPONENT))
            .text_color(rgb(0xffffff))
            .text_size(px(11.))
            .font_family(FONT)
            .child(self.0.clone())
    }
}

/// Components and sets (not variants inside sets), with their page.
pub fn list_assets(doc: &Document) -> Vec<(NodeId, NodeKind, String, String)> {
    let mut out = vec![];
    for page in doc.pages() {
        let page_name = doc.get(*page).map(|p| p.props.name.clone()).unwrap_or_default();
        for id in doc.descendants(*page) {
            let Some(n) = doc.get(id) else { continue };
            let in_set = n.parent.and_then(|p| doc.get(p)).is_some_and(|p| p.kind == NodeKind::ComponentSet);
            if (n.kind == NodeKind::Component && !in_set) || n.kind == NodeKind::ComponentSet {
                out.push((id, n.kind, n.props.name.clone(), page_name.clone()));
            }
        }
    }
    out
}

fn render_thumb(doc: &Document, id: NodeId) -> Option<Arc<RenderImage>> {
    let b = doc.page_bounds(id)?;
    let (w, h) = (THUMB_W as f64, THUMB_H as f64);
    let zoom = (w / b.width().max(1.0)).min(h / b.height().max(1.0)).min(2.0);
    let cam = Camera { zoom, pan_x: (w - b.width() * zoom) / 2.0 - b.x0 * zoom, pan_y: (h - b.height() * zoom) / 2.0 - b.y0 * zoom };
    let mut r = CpuRenderer::new(THUMB_W as u16, THUMB_H as u16, 0);
    r.render(doc, id, &cam, None);
    Some(crate::canvas::to_render_image(&r))
}

impl Editor {
    pub(crate) fn assets_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let search = self.field("asset_search", self.asset_query.clone(), window, cx);
        search.update(cx, |f, _| f.set_placeholder("Search assets"));
        let query = self.asset_query.to_lowercase();
        let (assets, version) = {
            let e = self.engine.borrow();
            (list_assets(e.document()), e.document().version())
        };
        let assets: Vec<_> = assets.into_iter().filter(|a| query.is_empty() || a.2.to_lowercase().contains(&query)).collect();

        // Refresh stale thumbnails (a few per frame).
        let mut budget = THUMBS_PER_FRAME;
        for (id, ..) in &assets {
            let stale = match self.asset_thumbs.get(id) {
                None => true,
                Some((_, v)) if *v == version => false,
                Some((_, v)) => {
                    let e = self.engine.borrow();
                    let doc = e.document();
                    doc.changed_since(*v).is_none_or(|changed| doc.descendants(*id).iter().any(|d| changed.contains(d)))
                }
            };
            if stale && budget > 0 {
                budget -= 1;
                let thumb = render_thumb(self.engine.borrow().document(), *id);
                if let Some(t) = thumb {
                    if let Some((old, _)) = self.asset_thumbs.insert(*id, (t, version)) {
                        window.drop_image(old).ok();
                    }
                }
            } else if !stale && let Some(entry) = self.asset_thumbs.get_mut(id) {
                entry.1 = version;
            }
        }
        if budget == 0 {
            self.wake_after(std::time::Duration::from_millis(16), cx);
        }

        let rows = assets.into_iter().map(|(id, kind, name, page)| {
            let thumb = self.asset_thumbs.get(&id).map(|(t, _)| t.clone());
            let drag = AssetDrag { component: id, name: name.clone().into() };
            div()
                .id(SharedString::from(format!("asset-{id}")))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_drag(drag, |d, _, _, cx| cx.new(|_| AssetDragPreview(d.name.clone())))
                .on_click(cx.listener(move |this, _, _, cx| this.place_instance_at_center(id, cx)))
                .child(
                    div()
                        .w(px(48.))
                        .h(px(32.))
                        .flex_none()
                        .rounded(px(3.))
                        .bg(rgb(0x1e1e1e))
                        .overflow_hidden()
                        .when_some(thumb, |d, t| d.child(img(t).w(px(48.)).h(px(32.)))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().truncate().text_color(rgb(COMPONENT)).child(format!("{} {name}", if kind == NodeKind::ComponentSet { "◈" } else { "❖" })))
                        .child(div().truncate().text_color(rgb(TEXT_MUTED)).child(page)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(div().px(px(12.)).py(px(8.)).child(search))
            .child(div().id("assets").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().children(rows).when(empty, |d| {
                d.child(div().px(px(16.)).py(px(8.)).text_color(rgb(TEXT_MUTED)).child(if self.asset_query.is_empty() {
                    "No components yet. Select a frame and press Ctrl+Alt+K."
                } else {
                    "No matches."
                }))
            }))
            .into_any_element()
    }

    pub(crate) fn place_instance_at_center(&mut self, component: NodeId, cx: &mut Context<Self>) {
        let b = self.canvas_bounds.get();
        let (x, y) = self.camera.get().screen_to_page(f32::from(b.size.width) as f64 / 2.0, f32::from(b.size.height) as f64 / 2.0);
        self.place_instance(component, kurbo::Point::new(x, y), cx);
    }

    /// Drops an instance centered at a window position.
    pub(crate) fn drop_asset(&mut self, drag: &AssetDrag, at: Point<Pixels>, cx: &mut Context<Self>) {
        let o = self.canvas_bounds.get().origin;
        let (x, y) = self.camera.get().screen_to_page(f32::from(at.x - o.x) as f64, f32::from(at.y - o.y) as f64);
        self.place_instance(drag.component, kurbo::Point::new(x, y), cx);
    }

    /// Instance of `component` (or a set's default variant) centered on a page point,
    /// inside the frame under it.
    fn place_instance(&mut self, component: NodeId, p: kurbo::Point, cx: &mut Context<Self>) {
        let (parent, local, size) = {
            let e = self.engine.borrow();
            let doc = e.document();
            let size = doc.get(component).map(|n| match n.kind {
                NodeKind::ComponentSet => n.children.first().and_then(|c| doc.get(*c)).map_or((100.0, 100.0), |c| (c.props.width, c.props.height)),
                _ => (n.props.width, n.props.height),
            }).unwrap_or((100.0, 100.0));
            drop(e);
            let parent = self.frame_at_point(p);
            let e = self.engine.borrow();
            let local = e.document().page_transform(parent).inverse() * p;
            (parent, local, size)
        };
        let cmd = json!({"command": "create_instance", "component": component.to_string(), "parent": parent.to_string(),
            "x": (local.x - size.0 / 2.0).round(), "y": (local.y - size.1 / 2.0).round()});
        if let Some(r) = self.run(cmd, cx)
            && let Some(id) = r["id"].as_str().and_then(|s| s.parse().ok())
        {
            self.engine.borrow_mut().select(vec![id]);
        }
    }
}
