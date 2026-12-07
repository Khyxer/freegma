//! Editor glue for on-canvas paint editing (gradient handles, image crop).
//! The math lives in `paint_edit.rs`; this only maps the pointer into the
//! layer, runs the engine commands and exposes the overlay to draw.
//!
//! Enter from the Fill/Stroke row's edit button; Esc, a click outside the
//! handles, or changing the selection leaves.

use crate::editor::{Drag, Editor};
use crate::paint_edit::{self as pe, CropHandle, CropHit, GradHandle, GradHit, GradKind, PaintOverlay};
use fg_model::{NodeId, Paint, ScaleMode};
use gpui::Context;
use kurbo::{Affine, Point as KPoint};
use serde_json::json;

const HIT: f64 = 7.0;

/// The paint being edited: `index` in the layer's fills (or strokes).
#[derive(Clone, Debug)]
pub(crate) struct PaintEdit {
    pub id: NodeId,
    pub stroke: bool,
    pub index: usize,
    /// Selected gradient stop.
    pub stop: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum What {
    Grad(GradHandle),
    Stop(usize),
    CropHandle(CropHandle),
    CropMove,
}

/// A drag in progress: every move recomputes from `start`, so nothing accumulates.
pub(crate) struct PaintDrag {
    id: NodeId,
    stroke: bool,
    index: usize,
    start: Paint,
    grab: KPoint,
    what: What,
    gesture: String,
    size: (f64, f64),
    page_t: Affine,
}

/// Whether a paint has geometry to edit on the canvas.
pub(crate) fn editable(p: &Paint) -> bool {
    p.gradient().is_some() || p.image().is_some_and(|i| i.scale_mode == ScaleMode::Crop)
}

impl Editor {
    pub(crate) fn toggle_paint_edit(&mut self, id: NodeId, stroke: bool, index: usize, cx: &mut Context<Self>) {
        let same = self.paint_edit.as_ref().is_some_and(|e| e.id == id && e.stroke == stroke && e.index == index);
        self.paint_edit = if same { None } else { Some(PaintEdit { id, stroke, index, stop: None }) };
        if !same {
            self.engine.borrow_mut().select(vec![id]);
        }
        cx.notify();
    }

    /// The edited paint, the layer's size and its page transform.
    fn paint_target(&self, pe: &PaintEdit) -> Option<(Paint, (f64, f64), Affine)> {
        let e = self.engine.borrow();
        let doc = e.document();
        let n = doc.get(pe.id)?;
        let paints = if pe.stroke { &n.props.strokes } else { &n.props.fills };
        let paint = paints.get(pe.index).filter(|p| editable(p))?.clone();
        Some((paint, (n.props.width, n.props.height), doc.page_transform(pe.id)))
    }

    /// Leaves editing when the layer isn't the only selection or the paint is gone.
    pub(crate) fn check_paint_edit(&mut self) {
        let Some(p) = self.paint_edit.clone() else { return };
        let single = self.engine.borrow().selection() == [p.id];
        if !single || self.paint_target(&p).is_none() {
            self.paint_edit = None;
        }
    }

    fn write_paint(&mut self, id: NodeId, stroke: bool, index: usize, paint: Paint, gesture: &str, cx: &mut Context<Self>) {
        let key = if stroke { "strokes" } else { "fills" };
        let mut paints = {
            let e = self.engine.borrow();
            let Some(n) = e.document().get(id) else { return };
            if stroke { n.props.strokes.clone() } else { n.props.fills.clone() }
        };
        if index >= paints.len() {
            return;
        }
        paints[index] = paint;
        self.run_merged(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), key: paints}]}), Some(gesture), cx);
    }

    /// Mouse down while editing a paint. Returns false when the click isn't
    /// on its handles (editing ends and the click selects as usual).
    pub(crate) fn mouse_down_paint(&mut self, p: KPoint, cx: &mut Context<Self>) -> bool {
        let Some(mut state) = self.paint_edit.clone() else { return false };
        let Some((paint, size, page_t)) = self.paint_target(&state) else {
            self.paint_edit = None;
            return false;
        };
        let (w, h) = size;
        let local = page_t.inverse() * p;
        let r = HIT / self.camera.get().zoom;
        let gesture = self.next_gesture("paint");
        let mut start = paint.clone();
        let what = if let (Some(kind), Some(g)) = (GradKind::of(&paint), paint.gradient()) {
            let Some(hd) = pe::grad_handles(&g.gradient_transform, kind, w, h) else {
                self.paint_edit = None;
                return false;
            };
            match pe::grad_hit(kind, &hd, &g.gradient_stops, local, r) {
                Some(GradHit::Handle(hd)) => What::Grad(hd),
                Some(GradHit::Stop(i)) => {
                    state.stop = Some(i);
                    What::Stop(i)
                }
                Some(GradHit::Line(t)) => {
                    let i = start.gradient_mut().map(|g| pe::add_stop(&mut g.gradient_stops, t)).unwrap_or(0);
                    state.stop = Some(i);
                    self.write_paint(state.id, state.stroke, state.index, start.clone(), &gesture, cx);
                    What::Stop(i)
                }
                None => {
                    self.paint_edit = None;
                    return false;
                }
            }
        } else if let Some(img) = paint.image() {
            match pe::crop_hit(&img.image_transform, w, h, local, r) {
                Some(CropHit::Handle(hd)) => What::CropHandle(hd),
                Some(CropHit::Inside) => What::CropMove,
                None => {
                    self.paint_edit = None;
                    return false;
                }
            }
        } else {
            return false;
        };
        self.paint_edit = Some(state.clone());
        self.drag = Some(Drag::Paint(PaintDrag { id: state.id, stroke: state.stroke, index: state.index, start, grab: local, what, gesture, size, page_t }));
        true
    }

    pub(crate) fn drag_paint(&mut self, d: PaintDrag, p: KPoint, shift: bool, cx: &mut Context<Self>) {
        let (w, h) = d.size;
        let local = d.page_t.inverse() * p;
        let mut paint = d.start.clone();
        match d.what {
            What::Grad(which) => {
                if let Some(kind) = GradKind::of(&paint)
                    && let Some(g) = paint.gradient_mut()
                    && let Some(t) = pe::drag_grad(&g.gradient_transform, kind, w, h, which, local)
                {
                    g.gradient_transform = t;
                }
            }
            What::Stop(i) => {
                if let Some(kind) = GradKind::of(&paint)
                    && let Some(g) = paint.gradient_mut()
                    && let Some(hd) = pe::grad_handles(&g.gradient_transform, kind, w, h)
                {
                    let (t, _) = pe::project(hd.start, hd.end, local);
                    pe::move_stop(&mut g.gradient_stops, i, t);
                }
            }
            What::CropHandle(hd) => {
                if let Paint::Image(img) = &mut paint
                    && let Some(t) = pe::crop_resize(&img.image_transform, w, h, hd, local, shift)
                {
                    img.image_transform = t;
                }
            }
            What::CropMove => {
                if let Paint::Image(img) = &mut paint
                    && let Some(t) = pe::crop_move(&img.image_transform, w, h, local - d.grab)
                {
                    img.image_transform = t;
                }
            }
        }
        self.write_paint(d.id, d.stroke, d.index, paint, &d.gesture, cx);
        self.drag = Some(Drag::Paint(d));
    }

    /// Keys while editing a paint; returns whether the key was handled.
    pub(crate) fn paint_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(mut state) = self.paint_edit.clone() else { return false };
        match key {
            "escape" => {
                self.paint_edit = None;
                true
            }
            // Delete never falls through to deleting the layer while editing.
            "delete" | "backspace" => {
                if let Some(i) = state.stop
                    && let Some((mut paint, ..)) = self.paint_target(&state)
                    && let Some(g) = paint.gradient_mut()
                    && pe::remove_stop(&mut g.gradient_stops, i)
                {
                    let gesture = self.next_gesture("paint");
                    self.write_paint(state.id, state.stroke, state.index, paint, &gesture, cx);
                    state.stop = None;
                    self.paint_edit = Some(state);
                } else if state.stop.is_some() {
                    self.set_status("A gradient needs at least two stops".into());
                }
                true
            }
            _ => false,
        }
    }

    /// What to draw, in page coordinates.
    pub(crate) fn paint_overlay(&self) -> Option<PaintOverlay> {
        let state = self.paint_edit.as_ref()?;
        let (paint, (w, h), page_t) = self.paint_target(state)?;
        let o = match (GradKind::of(&paint), paint.gradient(), paint.image()) {
            (Some(kind), Some(g), _) => pe::grad_overlay(&g.gradient_transform, kind, &g.gradient_stops, state.stop, w, h)?,
            (_, _, Some(img)) => pe::crop_overlay(&img.image_transform, w, h)?,
            _ => return None,
        };
        Some(o.map(page_t))
    }
}
