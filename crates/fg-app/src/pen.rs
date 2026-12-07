//! Pen tool state: anchors with Bézier handles, in page coordinates. Pure
//! logic (no UI) so it can be tested without a mouse.
//!
//! Interaction (like Figma): click adds a corner point; click and drag adds a
//! smooth point whose handles mirror the drag; clicking the first point
//! closes the path; Alt while dragging breaks the handle symmetry; Enter or
//! Escape finishes an open path. A pen can also continue an existing open
//! subpath of a vector (see `PenTarget` and `vector_edit::begin_continue`).

use fg_model::NodeId;
use kurbo::{BezPath, Point, Vec2};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub p: Point,
    /// Incoming and outgoing handles (absolute positions); `None` = corner.
    pub handle_in: Option<Point>,
    pub handle_out: Option<Point>,
}

/// Where a pen that edits an existing vector writes its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PenTarget {
    pub id: NodeId,
    pub path: usize,
    /// Subpath being continued; `None` = the pen's path is a new subpath.
    pub sub: Option<usize>,
    /// The subpath was continued from its first point, so the pen holds it reversed.
    pub reversed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Pen {
    pub anchors: Vec<Anchor>,
    /// The mouse is down: moving drags the handles of `drag_target`.
    pub dragging: bool,
    /// Anchor whose handles a drag edits (the last one, or the first when closing).
    drag_target: usize,
    pub closed: bool,
    /// Mouse position while not dragging, for the preview segment.
    pub hover: Option<Point>,
    /// Set when the pen edits an existing vector instead of making a new one.
    pub target: Option<PenTarget>,
    /// Handles of the drag target when the press happened (restored by tiny
    /// drags, and the incoming handle while Alt is held).
    drag_start: (Option<Point>, Option<Point>),
}

/// Drags shorter than this (page units at the current zoom) count as clicks.
const MIN_HANDLE: f64 = 0.5;

impl Pen {
    /// A pen that edits an existing vector, starting from `anchors`.
    pub fn with_target(anchors: Vec<Anchor>, target: PenTarget) -> Pen {
        Pen { anchors, target: Some(target), ..Default::default() }
    }

    /// Mouse down at `p`. `near_first` tells whether the press hit the first anchor.
    pub fn press(&mut self, p: Point, near_first: bool) {
        if near_first && self.anchors.len() >= 2 {
            self.closed = true;
            self.drag_target = 0;
        } else {
            self.anchors.push(Anchor { p, handle_in: None, handle_out: None });
            self.drag_target = self.anchors.len() - 1;
        }
        let a = &self.anchors[self.drag_target];
        self.drag_start = (a.handle_in, a.handle_out);
        self.dragging = true;
    }

    /// Mouse moved to `p`. While dragging, shapes the target anchor's handles
    /// (outgoing at `p`, incoming mirrored, or untouched when `independent`,
    /// i.e. Alt). `constrain` snaps the handle to 45°.
    pub fn moved(&mut self, p: Point, constrain: bool, independent: bool) {
        if !self.dragging {
            self.hover = Some(p);
            return;
        }
        let Some(a) = self.anchors.get_mut(self.drag_target) else { return };
        let mut d = p - a.p;
        if constrain {
            d = snap_45(d);
        }
        if d.hypot() < MIN_HANDLE {
            (a.handle_in, a.handle_out) = self.drag_start;
        } else {
            a.handle_out = Some(a.p + d);
            a.handle_in = if independent { self.drag_start.0 } else { Some(a.p - d) };
        }
    }

    /// Mouse up. Returns true when the path was just closed (finish it).
    pub fn release(&mut self) -> bool {
        self.dragging = false;
        self.closed
    }

    /// Where a new click would put the next anchor, with Shift snapping to 45°
    /// from the last anchor.
    pub fn constrain_point(&self, p: Point) -> Point {
        match self.anchors.last() {
            Some(last) => last.p + snap_45(p - last.p),
            None => p,
        }
    }

    pub fn can_finish(&self) -> bool {
        self.anchors.len() >= 2
    }

    /// The path drawn so far, plus a preview segment to `preview` if given.
    pub fn path(&self, preview: Option<Point>) -> BezPath {
        let mut path = BezPath::new();
        let Some(first) = self.anchors.first() else { return path };
        path.move_to(first.p);
        for w in self.anchors.windows(2) {
            segment(&mut path, &w[0], &w[1]);
        }
        if self.closed {
            segment(&mut path, self.anchors.last().expect("non-empty"), first);
            path.close_path();
        } else if let (Some(to), Some(last)) = (preview, self.anchors.last()) {
            segment(&mut path, last, &Anchor { p: to, handle_in: None, handle_out: None });
        }
        path
    }
}

pub(crate) fn segment(path: &mut BezPath, a: &Anchor, b: &Anchor) {
    if a.handle_out.is_none() && b.handle_in.is_none() {
        path.line_to(b.p);
    } else {
        path.curve_to(a.handle_out.unwrap_or(a.p), b.handle_in.unwrap_or(b.p), b.p);
    }
}

pub(crate) fn snap_45(d: Vec2) -> Vec2 {
    let len = d.hypot();
    if len == 0.0 {
        return d;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let a = (d.y.atan2(d.x) / step).round() * step;
    Vec2::new(a.cos(), a.sin()) * len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(pen: &mut Pen, x: f64, y: f64, near_first: bool) -> bool {
        pen.press(Point::new(x, y), near_first);
        pen.release()
    }

    #[test]
    fn corners_make_a_polyline_and_closing_finishes() {
        let mut pen = Pen::default();
        assert!(!click(&mut pen, 0.0, 0.0, false));
        assert!(!click(&mut pen, 100.0, 0.0, false));
        assert!(!click(&mut pen, 100.0, 100.0, false));
        assert_eq!(fg_model::path_to_svg(&pen.path(Some(Point::new(0.0, 100.0)))), "M 0 0 L 100 0 L 100 100 L 0 100");
        assert!(click(&mut pen, 0.0, 0.0, true), "clicking the first point closes");
        assert_eq!(fg_model::path_to_svg(&pen.path(None)), "M 0 0 L 100 0 L 100 100 L 0 0 Z");
    }

    #[test]
    fn dragging_makes_smooth_points() {
        let mut pen = Pen::default();
        click(&mut pen, 0.0, 0.0, false);
        pen.press(Point::new(100.0, 0.0), false);
        pen.moved(Point::new(100.0, 50.0), false, false);
        pen.release();
        let a = pen.anchors[1];
        assert_eq!((a.handle_out, a.handle_in), (Some(Point::new(100.0, 50.0)), Some(Point::new(100.0, -50.0))));
        assert_eq!(fg_model::path_to_svg(&pen.path(None)), "M 0 0 C 0 0 100 -50 100 0");
        // A tiny drag is a click: corner point.
        pen.press(Point::new(200.0, 0.0), false);
        pen.moved(Point::new(200.1, 0.0), false, false);
        pen.release();
        assert_eq!(pen.anchors[2].handle_out, None);
    }

    #[test]
    fn alt_drag_breaks_symmetry_and_tiny_drags_keep_handles() {
        let mut pen = Pen::default();
        click(&mut pen, 0.0, 0.0, false);
        pen.press(Point::new(100.0, 0.0), false);
        pen.moved(Point::new(100.0, 50.0), false, true);
        pen.release();
        let a = pen.anchors[1];
        assert_eq!((a.handle_out, a.handle_in), (Some(Point::new(100.0, 50.0)), None));
        // Alt toggled mid-drag: mirrored again.
        pen.press(Point::new(200.0, 0.0), false);
        pen.moved(Point::new(200.0, 20.0), false, true);
        pen.moved(Point::new(200.0, 20.0), false, false);
        assert_eq!(pen.anchors[2].handle_in, Some(Point::new(200.0, -20.0)));
        pen.release();
        // Pressing an existing handled anchor (closing) and not dragging keeps it.
        pen.press(Point::new(0.0, 0.0), true);
        pen.anchors[0].handle_out = Some(Point::new(0.0, 30.0));
        pen.drag_start = (None, pen.anchors[0].handle_out);
        pen.moved(Point::new(0.1, 0.0), false, false);
        assert_eq!(pen.anchors[0].handle_out, Some(Point::new(0.0, 30.0)));
    }

    #[test]
    fn shift_snaps_to_45_degrees() {
        let mut pen = Pen::default();
        click(&mut pen, 0.0, 0.0, false);
        let p = pen.constrain_point(Point::new(100.0, 8.0));
        assert!((p.y).abs() < 1e-9 && (p.x - 100.32).abs() < 0.01, "{p:?}");
        let p = pen.constrain_point(Point::new(50.0, 60.0));
        assert!((p.x - p.y).abs() < 1e-9, "{p:?}");
    }
}
