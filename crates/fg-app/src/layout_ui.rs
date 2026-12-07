//! Layout panels and overlays: constraints, layout grids (section and canvas
//! drawing), and the wrap / min-max controls of auto layout.

use crate::editor::{Editor, fmt};
use crate::theme::*;
use crate::tools::{ICON_EYE, ICON_EYE_OFF};
use crate::widgets::*;
use fg_model::{ConstraintType, Document, GridAlignment, GridPattern, LayoutGrid, Node, NodeId, NodeKind};
use fg_render::Camera;
use gpui::{Bounds, Context, PathBuilder, Pixels, SharedString, Window, div, point, prelude::*, px, rgb};
use kurbo::{Point, Rect};
use serde_json::json;

const H_CONSTRAINTS: [(ConstraintType, &str); 5] = [
    (ConstraintType::Min, "Left"),
    (ConstraintType::Max, "Right"),
    (ConstraintType::Stretch, "Left & right"),
    (ConstraintType::Center, "Center"),
    (ConstraintType::Scale, "Scale"),
];
const V_CONSTRAINTS: [(ConstraintType, &str); 5] = [
    (ConstraintType::Min, "Top"),
    (ConstraintType::Max, "Bottom"),
    (ConstraintType::Stretch, "Top & bottom"),
    (ConstraintType::Center, "Center"),
    (ConstraintType::Scale, "Scale"),
];
const PATTERNS: [(GridPattern, &str); 3] = [(GridPattern::Grid, "Grid"), (GridPattern::Columns, "Columns"), (GridPattern::Rows, "Rows")];
const ALIGNMENTS: [(GridAlignment, &str); 4] =
    [(GridAlignment::Stretch, "Stretch"), (GridAlignment::Min, "Start"), (GridAlignment::Center, "Center"), (GridAlignment::Max, "End")];

fn dd_trigger(label: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(4.))
        .h(px(24.))
        .px(px(6.))
        .rounded(px(3.))
        .bg(rgb(BG_FIELD))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(div().text_color(rgb(TEXT)).child(label.into()))
        .child(div().text_color(rgb(TEXT_MUTED)).child("▾"))
}

fn opt(v: Option<f64>) -> String {
    v.map_or_else(|| "–".into(), fmt)
}

/// Layout grid rectangles to draw, in page coordinates (corners, possibly
/// rotated), for frames on `page` whose bounds touch `view`.
pub(crate) fn grid_quads(doc: &Document, page: NodeId, view: Rect) -> Vec<([Point; 4], fg_model::Color)> {
    let mut out = vec![];
    let mut stack = vec![page];
    while let Some(id) = stack.pop() {
        let Some(n) = doc.get(id) else { continue };
        if !n.props.visible && n.kind != NodeKind::Page {
            continue;
        }
        stack.extend(n.children.iter().copied());
        if n.props.layout_grids.is_empty() || !n.kind.is_frame_like() {
            continue;
        }
        if doc.page_bounds(id).is_none_or(|b| b.intersect(view).area() <= 0.0) {
            continue;
        }
        let t = doc.page_transform(id);
        let (w, h) = (n.props.width, n.props.height);
        for g in n.props.layout_grids.iter().filter(|g| g.visible) {
            let rects: Vec<Rect> = match g.pattern {
                GridPattern::Columns => g.bands(w).into_iter().map(|(x, s)| Rect::new(x, 0.0, x + s, h)).collect(),
                GridPattern::Rows => g.bands(h).into_iter().map(|(y, s)| Rect::new(0.0, y, w, y + s)).collect(),
                GridPattern::Grid => {
                    // Grid: thin lines every section_size.
                    let line = 1.0;
                    let mut v: Vec<Rect> = g.bands(w).into_iter().skip(1).map(|(x, _)| Rect::new(x, 0.0, x + line, h)).collect();
                    v.extend(g.bands(h).into_iter().skip(1).map(|(y, _)| Rect::new(0.0, y, w, y + line)));
                    v
                }
            };
            for r in rects {
                let r = r.intersect(Rect::new(0.0, 0.0, w, h));
                if r.area() <= 0.0 {
                    continue;
                }
                out.push(([t * Point::new(r.x0, r.y0), t * Point::new(r.x1, r.y0), t * Point::new(r.x1, r.y1), t * Point::new(r.x0, r.y1)], g.color));
            }
        }
    }
    out
}

pub(crate) fn paint_grids(quads: &[([Point; 4], fg_model::Color)], camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window) {
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for (pts, color) in quads {
            let mut pb = PathBuilder::fill();
            for (i, p) in pts.iter().enumerate() {
                let (x, y) = camera.page_to_screen(p.x, p.y);
                let q = point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32));
                if i == 0 {
                    pb.move_to(q);
                } else {
                    pb.line_to(q);
                }
            }
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, crate::canvas::to_rgba(*color));
            }
        }
    });
}

impl Editor {
    /// Constraints of a layer inside a frame (not in an auto layout flow).
    pub(crate) fn constraints_section(&mut self, n: &Node, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let parent_ok = {
            let e = self.engine.borrow();
            let parent = n.parent.and_then(|p| e.document().get(p))?;
            let in_flow = parent.props.layout_mode != fg_model::LayoutMode::None && n.props.layout_positioning == fg_model::LayoutPositioning::Auto;
            parent.kind.is_frame_like() && !in_flow
        };
        if !parent_ok {
            return None;
        }
        let id = n.id;
        let c = n.props.constraints;
        let mut s = section().child(header("Constraints"));
        for (axis, list, current) in [("horizontal", &H_CONSTRAINTS, c.horizontal), ("vertical", &V_CONSTRAINTS, c.vertical)] {
            let selected = list.iter().position(|(t, _)| *t == current);
            let label = selected.map_or("–", |i| list[i].1);
            let options = list.iter().map(|(_, l)| SharedString::from(*l)).collect();
            let list = *list;
            let dd = self.dropdown(&format!("constraint-{axis}"), dd_trigger(label), options, selected, move |this, i, cx| {
                let mut cons = c;
                if axis == "horizontal" {
                    cons.horizontal = list[i].0;
                } else {
                    cons.vertical = list[i].0;
                }
                this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "constraints": cons}]}), cx);
            }, cx);
            s = s.child(div().flex().items_center().gap(px(8.)).child(div().w(px(14.)).text_color(rgb(TEXT_MUTED)).child(if axis == "horizontal" { "↔" } else { "↕" })).child(dd.flex_1()));
        }
        Some(s)
    }

    fn edit_grids(&mut self, id: NodeId, f: impl FnOnce(&mut Vec<LayoutGrid>), cx: &mut Context<Self>) {
        let grids = {
            let e = self.engine.borrow();
            let Some(n) = e.document().get(id) else { return };
            let mut g = n.props.layout_grids.clone();
            f(&mut g);
            g
        };
        self.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "layout_grids": grids}]}), cx);
    }

    /// Layout grids of a frame.
    pub(crate) fn layout_grids_section(&mut self, n: &Node, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !n.kind.is_frame_like() {
            return None;
        }
        let id = n.id;
        let add = icon_button("add-grid", "+").on_click(cx.listener(move |this, _, _, cx| {
            this.edit_grids(id, |g| g.push(serde_json::from_value(json!({"pattern": "GRID"})).expect("valid grid")), cx);
        }));
        let mut s = section().child(header("Layout grid").child(add));
        for (i, g) in n.props.layout_grids.iter().enumerate() {
            let visible = g.visible;
            let selected = PATTERNS.iter().position(|(p, _)| *p == g.pattern);
            let options = PATTERNS.iter().map(|(_, l)| SharedString::from(*l)).collect();
            let pattern = self.dropdown(&format!("grid-pattern-{i}"), dd_trigger(selected.map_or("", |k| PATTERNS[k].1)), options, selected, move |this, k, cx| {
                this.edit_grids(id, |gs| {
                    if let Some(g) = gs.get_mut(i) {
                        g.pattern = PATTERNS[k].0;
                    }
                }, cx);
            }, cx);
            let eye = svg_button(format!("grid-vis-{i}"), if visible { ICON_EYE } else { ICON_EYE_OFF }).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_grids(id, |gs| {
                    if let Some(g) = gs.get_mut(i) {
                        g.visible = !visible;
                    }
                }, cx);
            }));
            let remove = icon_button(format!("grid-rm-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                this.edit_grids(id, |gs| {
                    if i < gs.len() {
                        gs.remove(i);
                    }
                }, cx);
            }));
            let color = self.field(&format!("grid:{i}:color"), g.color.to_string().trim_start_matches('#').to_string(), window, cx);
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(pattern.flex_1())
                    .child(div().size(px(14.)).flex_none().rounded(px(2.)).border_1().border_color(rgb(BORDER)).bg(crate::canvas::to_rgba(g.color.with_alpha(1.0))))
                    .child(div().w(px(72.)).flex_none().child(color))
                    .child(eye)
                    .child(remove),
            );
            if g.pattern == GridPattern::Grid {
                let size = self.field(&format!("grid:{i}:section_size"), fmt(g.section_size), window, cx);
                s = s.child(row2(labeled_auto("Size", size), div().flex_1()));
            } else {
                let count = self.field(&format!("grid:{i}:count"), g.count.to_string(), window, cx);
                let gutter = self.field(&format!("grid:{i}:gutter_size"), fmt(g.gutter_size), window, cx);
                let offset = self.field(&format!("grid:{i}:offset"), fmt(g.offset), window, cx);
                let sel = ALIGNMENTS.iter().position(|(a, _)| *a == g.alignment);
                let options = ALIGNMENTS.iter().map(|(_, l)| SharedString::from(*l)).collect();
                let align = self.dropdown(&format!("grid-align-{i}"), dd_trigger(sel.map_or("", |k| ALIGNMENTS[k].1)), options, sel, move |this, k, cx| {
                    this.edit_grids(id, |gs| {
                        if let Some(g) = gs.get_mut(i) {
                            g.alignment = ALIGNMENTS[k].0;
                        }
                    }, cx);
                }, cx);
                s = s.child(row2(labeled_auto("Count", count), labeled_auto("Gutter", gutter)));
                let mut row = div().flex().items_center().gap(px(8.)).child(div().flex_1().child(align)).child(div().flex_1().child(labeled_auto("Margin", offset)));
                if g.alignment != GridAlignment::Stretch {
                    let size = self.field(&format!("grid:{i}:section_size"), fmt(g.section_size), window, cx);
                    row = row.child(div().w(px(64.)).child(labeled_auto("W", size)));
                }
                s = s.child(row);
            }
        }
        Some(s)
    }

    /// Commits a "grid:<i>:<field>" panel field of the selected frame.
    pub(crate) fn apply_grid_field(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        let parts: Vec<&str> = key.split(':').collect();
        let (Some(i), Some(field)) = (parts.get(1).and_then(|i| i.parse::<usize>().ok()), parts.get(2).copied()) else { return };
        let Some(id) = self.engine.borrow().selection().first().copied() else { return };
        let num = value.trim().replace(',', ".").parse::<f64>();
        let mut err = None;
        self.edit_grids(id, |gs| {
            let Some(g) = gs.get_mut(i) else { return };
            match (field, num) {
                ("color", _) => match format!("#{}", value.trim().trim_start_matches('#')).parse::<fg_model::Color>() {
                    // A 6-digit color keeps the grid's transparency.
                    Ok(c) if value.trim().trim_start_matches('#').len() <= 6 => g.color = c.with_alpha(g.color.a),
                    Ok(c) => g.color = c,
                    Err(_) => err = Some(format!("'{value}' is not a hex color")),
                },
                ("count", Ok(v)) if v >= 1.0 => g.count = v.round() as u32,
                ("section_size", Ok(v)) if v >= 1.0 => g.section_size = v,
                ("gutter_size", Ok(v)) if v >= 0.0 => g.gutter_size = v,
                ("offset", Ok(v)) => g.offset = v,
                _ => err = Some(format!("'{value}' is not a valid value")),
            }
        }, cx);
        if let Some(e) = err {
            self.set_status(e);
        }
    }

    /// Wrap, row gap and min/max size rows for the auto layout section.
    pub(crate) fn auto_layout_extras(&mut self, n: &Node, auto: bool, parent_auto: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let p = &n.props;
        let id = n.id;
        let mut rows = vec![];
        if auto && p.layout_mode == fg_model::LayoutMode::Horizontal {
            let wrap = p.layout_wrap == fg_model::LayoutWrap::Wrap;
            let mut r = div().flex().gap(px(2.));
            for (label, value, on) in [("No wrap", "NO_WRAP", !wrap), ("Wrap", "WRAP", wrap)] {
                r = r.child(toggle(format!("al-wrap-{value}"), label, on).on_click(cx.listener(move |this, _, _, cx| {
                    this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "layout_wrap": value}]}), cx);
                })));
            }
            rows.push(r);
            if wrap {
                let gap = self.field("counter_axis_spacing", fmt(p.counter_axis_spacing), window, cx);
                let between = p.counter_axis_align_content == fg_model::AlignContent::SpaceBetween;
                let content = toggle("al-content", "Rows: between", between).on_click(cx.listener(move |this, _, _, cx| {
                    let v = if between { "AUTO" } else { "SPACE_BETWEEN" };
                    this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "counter_axis_align_content": v}]}), cx);
                }));
                rows.push(row2(labeled("⇳", gap), content));
            }
        }
        if auto || parent_auto {
            let min_w = self.field("min_width", opt(p.min_width), window, cx);
            let max_w = self.field("max_width", opt(p.max_width), window, cx);
            let min_h = self.field("min_height", opt(p.min_height), window, cx);
            let max_h = self.field("max_height", opt(p.max_height), window, cx);
            rows.push(row2(labeled_auto("Min W", min_w), labeled_auto("Max W", max_w)));
            rows.push(row2(labeled_auto("Min H", min_h), labeled_auto("Max H", max_h)));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_quads_follow_frames() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let id = doc.alloc_id();
        let mut props = NodeKind::Frame.default_props();
        props.x = 100.0;
        props.width = 100.0;
        props.height = 50.0;
        props.layout_grids = vec![serde_json::from_value(json!({"pattern": "COLUMNS", "count": 2, "gutter_size": 10, "offset": 5})).unwrap()];
        doc.apply(&fg_model::Op::Insert { id, kind: NodeKind::Frame, parent: page, index: 0, props: Box::new(props) }).unwrap();
        let q = grid_quads(&doc, page, Rect::new(0.0, 0.0, 1000.0, 1000.0));
        assert_eq!(q.len(), 2);
        // Columns: (100 - 2*5 - 10) / 2 = 40 wide, starting at 5 and 55.
        assert_eq!((q[0].0[0].x, q[0].0[1].x, q[1].0[0].x), (105.0, 145.0, 155.0));
        assert!(grid_quads(&doc, page, Rect::new(500.0, 500.0, 600.0, 600.0)).is_empty(), "culled outside the view");
    }
}
