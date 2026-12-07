//! Vector point editing: a VECTOR's paths as anchors with Bézier handles, and
//! the edits the canvas makes on them. Pure logic (no UI), so it can be tested
//! without a mouse.
//!
//! Interaction (like Figma): double-click a vector (or a rectangle/ellipse,
//! which becomes one) or press Enter to edit its points; click selects an
//! anchor, Shift+click adds/removes, dragging empty space draws a marquee and
//! Ctrl+A selects all; dragging a selected anchor moves every selected one
//! (Alt on a handle breaks the symmetry); click a segment to add a point;
//! Ctrl+drag a segment bends it; double-click an anchor to toggle
//! corner/smooth; Delete removes the selected points; Escape, Enter or a
//! click outside exits.

use crate::pen::{Anchor, Pen, PenTarget, segment};
use fg_model::NodeId;
use kurbo::{Affine, BezPath, CubicBez, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, Rect, Vec2};

/// Editor state while a vector's points are being edited. The anchors aren't
/// cached: they're read from the document every time, because the engine
/// moves the layer's box (and rewrites its paths) after every change.
#[derive(Clone, Debug)]
pub struct VectorEdit {
    pub id: NodeId,
    /// Selected anchors (indices are only valid until the paths change shape).
    pub selected: Vec<PointRef>,
}

/// One subpath: a run of anchors, closed or open.
#[derive(Clone, Debug, PartialEq)]
pub struct SubPath {
    pub anchors: Vec<Anchor>,
    pub closed: bool,
}

/// Every path of a layer (one per `vector_paths` entry), as subpaths.
pub type Paths = Vec<Vec<SubPath>>;

/// An anchor: path, subpath and anchor index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PointRef {
    pub path: usize,
    pub sub: usize,
    pub index: usize,
}

/// What part of an anchor a drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Anchor,
    In,
    Out,
}

/// Handles closer than this to their anchor count as no handle.
const EPS: f64 = 1e-6;

fn handle(anchor: Point, h: Point) -> Option<Point> {
    ((h - anchor).hypot() > EPS).then_some(h)
}

/// Splits a path into subpaths of anchors. Quadratic segments become cubics;
/// an explicit closing segment back onto the first point is merged into it.
pub fn from_bez(path: &BezPath) -> Vec<SubPath> {
    let mut subs: Vec<SubPath> = vec![];
    let mut cur: Option<SubPath> = None;
    let finish = |cur: &mut Option<SubPath>, subs: &mut Vec<SubPath>| {
        if let Some(mut s) = cur.take() {
            if s.closed && s.anchors.len() > 1 {
                let (first, last) = (s.anchors[0], *s.anchors.last().expect("non-empty"));
                if (first.p - last.p).hypot() < 1e-3 {
                    s.anchors[0].handle_in = last.handle_in;
                    s.anchors.pop();
                }
            }
            // A lone point (a bare MoveTo) has nothing to edit.
            if s.anchors.len() > 1 {
                subs.push(s);
            }
        }
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                finish(&mut cur, &mut subs);
                cur = Some(SubPath { anchors: vec![Anchor { p, handle_in: None, handle_out: None }], closed: false });
            }
            PathEl::LineTo(p) => {
                if let Some(s) = &mut cur {
                    s.anchors.push(Anchor { p, handle_in: None, handle_out: None });
                }
            }
            PathEl::QuadTo(a, p) => {
                if let Some(s) = &mut cur {
                    let p0 = s.anchors.last().expect("non-empty").p;
                    let c1 = p0 + (a - p0) * (2.0 / 3.0);
                    let c2 = p + (a - p) * (2.0 / 3.0);
                    push_curve(s, c1, c2, p);
                }
            }
            PathEl::CurveTo(a, b, p) => {
                if let Some(s) = &mut cur {
                    push_curve(s, a, b, p);
                }
            }
            PathEl::ClosePath => {
                if let Some(s) = &mut cur {
                    s.closed = true;
                    let start = s.anchors[0].p;
                    finish(&mut cur, &mut subs);
                    // Drawing may continue from the start point without a MoveTo.
                    cur = Some(SubPath { anchors: vec![Anchor { p: start, handle_in: None, handle_out: None }], closed: false });
                }
            }
        }
    }
    finish(&mut cur, &mut subs);
    subs
}

fn push_curve(s: &mut SubPath, a: Point, b: Point, p: Point) {
    let last = s.anchors.last_mut().expect("non-empty");
    last.handle_out = handle(last.p, a);
    s.anchors.push(Anchor { p, handle_in: handle(p, b), handle_out: None });
}

/// Writes subpaths back as a path (closed ones end with an explicit segment
/// to the first point, then Z).
pub fn to_bez(subs: &[SubPath]) -> BezPath {
    let mut path = BezPath::new();
    for s in subs {
        let Some(first) = s.anchors.first() else { continue };
        path.move_to(first.p);
        for w in s.anchors.windows(2) {
            segment(&mut path, &w[0], &w[1]);
        }
        if s.closed {
            segment(&mut path, s.anchors.last().expect("non-empty"), first);
            path.close_path();
        }
    }
    path
}

pub fn transform(paths: &mut Paths, t: Affine) {
    for a in paths.iter_mut().flatten().flat_map(|s| s.anchors.iter_mut()) {
        a.p = t * a.p;
        a.handle_in = a.handle_in.map(|h| t * h);
        a.handle_out = a.handle_out.map(|h| t * h);
    }
}

pub fn get(paths: &Paths, r: PointRef) -> Option<&Anchor> {
    paths.get(r.path)?.get(r.sub)?.anchors.get(r.index)
}

fn get_mut(paths: &mut Paths, r: PointRef) -> Option<&mut Anchor> {
    paths.get_mut(r.path)?.get_mut(r.sub)?.anchors.get_mut(r.index)
}

/// Every anchor, in order.
pub fn anchors(paths: &Paths) -> impl Iterator<Item = (PointRef, &Anchor)> {
    paths.iter().enumerate().flat_map(|(pi, subs)| {
        subs.iter().enumerate().flat_map(move |(si, s)| s.anchors.iter().enumerate().map(move |(i, a)| (PointRef { path: pi, sub: si, index: i }, a)))
    })
}

/// The anchors before and after `r` in its subpath (wrapping when closed).
fn neighbors(paths: &Paths, r: PointRef) -> (Option<PointRef>, Option<PointRef>) {
    let Some(s) = paths.get(r.path).and_then(|p| p.get(r.sub)) else { return (None, None) };
    let n = s.anchors.len();
    let at = |index| PointRef { index, ..r };
    let prev = if r.index > 0 { Some(at(r.index - 1)) } else if s.closed && n > 1 { Some(at(n - 1)) } else { None };
    let next = if r.index + 1 < n { Some(at(r.index + 1)) } else if s.closed && n > 1 { Some(at(0)) } else { None };
    (prev, next)
}

/// Handles shown for the selected anchors: their own, and the facing handles
/// of their neighbors (like Figma). Returns (anchor ref, which, anchor
/// position, handle position), without repeats.
pub fn visible_handles(paths: &Paths, sel: &[PointRef]) -> Vec<(PointRef, Part, Point, Point)> {
    type H = (PointRef, Part, Point, Point);
    let add = |out: &mut Vec<H>, r: PointRef, part: Part, a: Point, h: Point| {
        if !out.iter().any(|o| o.0 == r && o.1 == part) {
            out.push((r, part, a, h));
        }
    };
    let mut out: Vec<H> = vec![];
    for &r in sel {
        let Some(a) = get(paths, r) else { continue };
        if let Some(h) = a.handle_in {
            add(&mut out, r, Part::In, a.p, h);
        }
        if let Some(h) = a.handle_out {
            add(&mut out, r, Part::Out, a.p, h);
        }
        let (prev, next) = neighbors(paths, r);
        if let Some(pr) = prev
            && pr != r
            && let Some(pa) = get(paths, pr)
            && let Some(h) = pa.handle_out
        {
            add(&mut out, pr, Part::Out, pa.p, h);
        }
        if let Some(nr) = next
            && nr != r
            && let Some(na) = get(paths, nr)
            && let Some(h) = na.handle_in
        {
            add(&mut out, nr, Part::In, na.p, h);
        }
    }
    out
}

/// Shift+click: adds `r` to the selection or removes it. Returns whether it
/// is selected afterwards.
pub fn toggle_selected(sel: &mut Vec<PointRef>, r: PointRef) -> bool {
    if let Some(i) = sel.iter().position(|s| *s == r) {
        sel.remove(i);
        false
    } else {
        sel.push(r);
        true
    }
}

/// Anchors whose position lies inside `rect` (marquee selection).
pub fn anchors_in_rect(paths: &Paths, rect: Rect) -> Vec<PointRef> {
    anchors(paths).filter(|(_, a)| rect.contains(a.p)).map(|(r, _)| r).collect()
}

/// Every anchor (Ctrl+A).
pub fn all_anchors(paths: &Paths) -> Vec<PointRef> {
    anchors(paths).map(|(r, _)| r).collect()
}

/// Positions of every anchor not in `exclude`, as zero-size rectangles for
/// `snap` (so dragged anchors align with the others of the same vector).
pub fn anchor_targets(paths: &Paths, exclude: &[PointRef]) -> Vec<Rect> {
    anchors(paths).filter(|(r, _)| !exclude.contains(r)).map(|(_, a)| Rect::from_points(a.p, a.p)).collect()
}

/// Moves several anchors (with their handles) by `d`.
pub fn move_anchors(paths: &mut Paths, refs: &[PointRef], d: Vec2) {
    for r in refs {
        move_anchor(paths, *r, d);
    }
}

/// Moves an anchor and its handles by `d`.
pub fn move_anchor(paths: &mut Paths, r: PointRef, d: Vec2) {
    if let Some(a) = get_mut(paths, r) {
        a.p += d;
        a.handle_in = a.handle_in.map(|h| h + d);
        a.handle_out = a.handle_out.map(|h| h + d);
    }
}

/// Puts a handle at `to`. Unless `independent` (Alt), a smooth point keeps its
/// other handle opposite (with its own length), like Figma's mirrored angle.
pub fn move_handle(paths: &mut Paths, r: PointRef, part: Part, to: Point, independent: bool) {
    let Some(a) = get_mut(paths, r) else { return };
    let (this, other) = match part {
        Part::In => (a.handle_in, a.handle_out),
        Part::Out => (a.handle_out, a.handle_in),
        Part::Anchor => return,
    };
    let smooth = match (this, other) {
        (Some(h), Some(o)) => {
            let (u, v) = (h - a.p, a.p - o);
            u.hypot() > EPS && v.hypot() > EPS && (u.cross(v) / (u.hypot() * v.hypot())).abs() < 0.02 && u.dot(v) > 0.0
        }
        _ => false,
    };
    let new = handle(a.p, to);
    let new_other = match (new, other) {
        (Some(n), Some(o)) if smooth && !independent => {
            let dir = (a.p - n).normalize();
            Some(a.p + dir * (o - a.p).hypot())
        }
        _ => other,
    };
    match part {
        Part::In => (a.handle_in, a.handle_out) = (new, new_other),
        _ => (a.handle_out, a.handle_in) = (new, new_other),
    }
}

/// Double-click on an anchor: a smooth point becomes a corner, a corner gets
/// smooth handles along the direction between its neighbors.
pub fn toggle_smooth(paths: &mut Paths, r: PointRef) {
    let (prev, next) = neighbors(paths, r);
    let prev = prev.and_then(|pr| get(paths, pr)).map(|a| a.p);
    let next = next.and_then(|nr| get(paths, nr)).map(|a| a.p);
    let Some(a) = get_mut(paths, r) else { return };
    if a.handle_in.is_some() || a.handle_out.is_some() {
        a.handle_in = None;
        a.handle_out = None;
        return;
    }
    let (dir, len_in, len_out) = match (prev, next) {
        (Some(p), Some(n)) => ((n - p).normalize(), (a.p - p).hypot() / 3.0, (n - a.p).hypot() / 3.0),
        (None, Some(n)) => ((n - a.p).normalize(), (n - a.p).hypot() / 3.0, (n - a.p).hypot() / 3.0),
        (Some(p), None) => ((a.p - p).normalize(), (a.p - p).hypot() / 3.0, (a.p - p).hypot() / 3.0),
        (None, None) => return,
    };
    if !dir.is_finite() {
        return;
    }
    a.handle_in = handle(a.p, a.p - dir * len_in);
    a.handle_out = handle(a.p, a.p + dir * len_out);
}

/// What's left after deleting an anchor.
#[derive(Debug, PartialEq, Eq)]
pub enum Deleted {
    /// Points remain.
    Some,
    /// No points left: delete the layer.
    Empty,
}

/// Deletes several anchors at once, joining the neighbors of each run.
/// Subpaths left with fewer than two points disappear.
pub fn delete_anchors(paths: &mut Paths, refs: &[PointRef]) -> Deleted {
    let mut refs = refs.to_vec();
    refs.sort();
    refs.dedup();
    // Highest index first, so earlier removals don't shift later ones.
    for r in refs.iter().rev() {
        if let Some(s) = paths.get_mut(r.path).and_then(|p| p.get_mut(r.sub))
            && r.index < s.anchors.len()
        {
            s.anchors.remove(r.index);
        }
    }
    for subs in paths.iter_mut() {
        subs.retain(|s| s.anchors.len() >= 2);
        for s in subs.iter_mut() {
            if s.closed && s.anchors.len() < 3 && s.anchors.iter().all(|a| a.handle_in.is_none() && a.handle_out.is_none()) {
                // A closed straight "path" of two points is just a line.
                s.closed = false;
            }
        }
    }
    // Empty paths stay (so indices keep matching `vector_paths`); writers skip them.
    if paths.iter().all(|p| p.is_empty()) { Deleted::Empty } else { Deleted::Some }
}

/// The open-subpath endpoint nearest to `p` within `max_dist` (the pen
/// continues from it).
pub fn endpoint_at(paths: &Paths, p: Point, max_dist: f64) -> Option<PointRef> {
    anchors(paths)
        .filter(|(r, _)| {
            let s = &paths[r.path][r.sub];
            !s.closed && (r.index == 0 || r.index + 1 == s.anchors.len())
        })
        .map(|(r, a)| (r, a.p.distance(p)))
        .filter(|(_, d)| *d <= max_dist)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(r, _)| r)
}

/// A pen that continues the open subpath ending at `r`: new points append to
/// that end. (A path continued from its first point is held reversed.)
pub fn begin_continue(paths: &Paths, r: PointRef, id: NodeId) -> Option<Pen> {
    let s = paths.get(r.path)?.get(r.sub)?;
    let n = s.anchors.len();
    if s.closed || n < 2 || !(r.index == 0 || r.index + 1 == n) {
        return None;
    }
    let reversed = r.index == 0;
    let anchors = if reversed { reversed_anchors(&s.anchors) } else { s.anchors.clone() };
    Some(Pen::with_target(anchors, PenTarget { id, path: r.path, sub: Some(r.sub), reversed }))
}

/// A pen that adds a new subpath to path `path` of vector `id`.
pub fn begin_new_subpath(id: NodeId, path: usize) -> Pen {
    Pen::with_target(vec![], PenTarget { id, path, sub: None, reversed: false })
}

fn reversed_anchors(a: &[Anchor]) -> Vec<Anchor> {
    a.iter().rev().map(|a| Anchor { p: a.p, handle_in: a.handle_out, handle_out: a.handle_in }).collect()
}

/// Writes a finished pen (with a target) back into `paths`. Returns false
/// when the pen has no target or too few points.
pub fn apply_pen(paths: &mut Paths, pen: &Pen) -> bool {
    let Some(t) = &pen.target else { return false };
    if !pen.can_finish() {
        return false;
    }
    let anchors = if t.reversed { reversed_anchors(&pen.anchors) } else { pen.anchors.clone() };
    let sub = SubPath { anchors, closed: pen.closed };
    while paths.len() <= t.path {
        paths.push(vec![]);
    }
    match t.sub {
        Some(i) if i < paths[t.path].len() => paths[t.path][i] = sub,
        _ => paths[t.path].push(sub),
    }
    true
}

/// Ctrl+drag on a segment: reshapes the segment starting at `r` so its curve
/// passes through `to` at parameter `t` (both handles move together; straight
/// segments become curves).
pub fn bend_segment(paths: &mut Paths, r: PointRef, t: f64, to: Point) {
    let (_, next) = neighbors(paths, r);
    let Some(next) = next.filter(|n| *n != r) else { return };
    let (Some(a), Some(b)) = (get(paths, r).copied(), get(paths, next).copied()) else { return };
    let (p1, p2) = if a.handle_out.is_none() && b.handle_in.is_none() {
        (a.p + (b.p - a.p) / 3.0, a.p + (b.p - a.p) * (2.0 / 3.0))
    } else {
        (a.handle_out.unwrap_or(a.p), b.handle_in.unwrap_or(b.p))
    };
    let t = t.clamp(0.1, 0.9);
    let cur = CubicBez::new(a.p, p1, p2, b.p).eval(t);
    let d = (to - cur) / (3.0 * t * (1.0 - t));
    if let Some(a) = get_mut(paths, r) {
        a.handle_out = handle(a.p, p1 + d);
    }
    if let Some(b) = get_mut(paths, next) {
        b.handle_in = handle(b.p, p2 + d);
    }
}

/// The segment that starts at anchor `r`, as a curve (a line when it has no handles).
fn seg(paths: &Paths, r: PointRef) -> Option<PathSeg> {
    let (_, next) = neighbors(paths, r);
    let (a, b) = (get(paths, r)?, get(paths, next?)?);
    if next? == r {
        return None;
    }
    Some(match (a.handle_out, b.handle_in) {
        (None, None) => PathSeg::Line(Line::new(a.p, b.p)),
        (o, i) => PathSeg::Cubic(CubicBez::new(a.p, o.unwrap_or(a.p), i.unwrap_or(b.p), b.p)),
    })
}

/// The segment nearest to `p` within `max_dist`: (its start anchor, curve
/// parameter, distance).
pub fn nearest_segment(paths: &Paths, p: Point, max_dist: f64) -> Option<(PointRef, f64, f64)> {
    let mut best: Option<(PointRef, f64, f64)> = None;
    for (r, _) in anchors(paths) {
        let Some(s) = seg(paths, r) else { continue };
        let n = s.nearest(p, 1e-6);
        let d = n.distance_sq.sqrt();
        if d <= max_dist && best.is_none_or(|b| d < b.2) {
            best = Some((r, n.t, d));
        }
    }
    best
}

/// Splits the segment starting at `r` at parameter `t` without changing its
/// shape. Returns the new anchor.
pub fn insert_anchor(paths: &mut Paths, r: PointRef, t: f64) -> Option<PointRef> {
    let s = seg(paths, r)?;
    let (_, next) = neighbors(paths, r);
    let next = next?;
    let new_index = r.index + 1;
    let anchor = match s {
        PathSeg::Line(l) => Anchor { p: l.eval(t), handle_in: None, handle_out: None },
        PathSeg::Cubic(c) => {
            let (l, rt) = (c.subsegment(0.0..t), c.subsegment(t..1.0));
            if let Some(a) = get_mut(paths, r) {
                a.handle_out = handle(a.p, l.p1);
            }
            if let Some(b) = get_mut(paths, next) {
                b.handle_in = handle(b.p, rt.p2);
            }
            Anchor { p: l.p3, handle_in: handle(l.p3, l.p2), handle_out: handle(l.p3, rt.p1) }
        }
        PathSeg::Quad(_) => return None,
    };
    paths[r.path][r.sub].anchors.insert(new_index, anchor);
    Some(PointRef { index: new_index, ..r })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fg_model::path_to_svg;

    fn parse(d: &str) -> Paths {
        vec![from_bez(&BezPath::from_svg(d).unwrap())]
    }

    fn svg(paths: &Paths) -> String {
        path_to_svg(&to_bez(&paths[0]))
    }

    fn r(index: usize) -> PointRef {
        PointRef { path: 0, sub: 0, index }
    }

    #[test]
    fn round_trips_open_closed_and_curves() {
        for d in [
            "M 0 0 L 100 0 L 100 100",
            "M 0 0 L 100 0 L 100 100 L 0 0 Z",
            "M 0 0 C 0 0 100 -50 100 0",
            "M 0 0 L 10 0 L 10 10 L 0 0 Z M 20 20 L 30 20",
        ] {
            assert_eq!(path_to_svg(&to_bez(&from_bez(&BezPath::from_svg(d).unwrap()))), d);
        }
        // An implicit closing segment becomes explicit; the shape is the same.
        let p = parse("M 0 0 L 100 0 L 100 100 Z");
        assert_eq!(p[0][0].anchors.len(), 3);
        assert_eq!(svg(&p), "M 0 0 L 100 0 L 100 100 L 0 0 Z");
        // A curved closing segment keeps its handle on the first anchor.
        let p = parse("M 0 0 L 100 0 C 100 50 50 0 0 0 Z");
        assert_eq!(p[0][0].anchors.len(), 2);
        assert_eq!(p[0][0].anchors[0].handle_in, Some(Point::new(50.0, 0.0)));
        // Quadratics become cubics.
        let p = parse("M 0 0 Q 50 100 100 0");
        assert_eq!(svg(&p), "M 0 0 C 33.333 66.667 66.667 66.667 100 0");
    }

    #[test]
    fn moving_anchors_and_handles() {
        let mut p = parse("M 0 0 C 0 0 90 -50 100 0 C 110 50 200 0 200 0");
        move_anchor(&mut p, r(1), Vec2::new(0.0, 10.0));
        assert_eq!(svg(&p), "M 0 0 C 0 0 90 -40 100 10 C 110 60 200 0 200 0");
        // Smooth point: the other handle stays opposite, with its own length.
        move_handle(&mut p, r(1), Part::Out, Point::new(100.0, 30.0), false);
        let a = get(&p, r(1)).unwrap();
        assert_eq!(a.handle_out, Some(Point::new(100.0, 30.0)));
        let h = a.handle_in.unwrap();
        assert!((h.x - 100.0).abs() < 1e-9 && (h.y - (10.0 - 2600f64.sqrt())).abs() < 1e-6, "{h:?}");
        // Alt: independent.
        move_handle(&mut p, r(1), Part::In, Point::new(80.0, 10.0), true);
        assert_eq!(get(&p, r(1)).unwrap().handle_out, Some(Point::new(100.0, 30.0)));
        // Dragging a handle onto its anchor removes it.
        move_handle(&mut p, r(1), Part::In, Point::new(100.0, 10.0), true);
        assert_eq!(get(&p, r(1)).unwrap().handle_in, None);
    }

    #[test]
    fn visible_handles_include_facing_neighbor_handles() {
        let p = parse("M 0 0 C 10 0 90 -50 100 0 C 110 50 190 0 200 0");
        let v = visible_handles(&p, &[r(1)]);
        assert_eq!(v.len(), 4);
        let v = visible_handles(&p, &[r(0)]);
        assert_eq!(v.iter().map(|h| (h.0.index, h.1)).collect::<Vec<_>>(), vec![(0, Part::Out), (1, Part::In)]);
    }

    #[test]
    fn insert_splits_without_changing_shape() {
        let mut p = parse("M 0 0 L 100 0 L 100 100 L 0 0 Z");
        let n = insert_anchor(&mut p, r(2), 0.5).unwrap();
        assert_eq!(n, r(3));
        assert_eq!(svg(&p), "M 0 0 L 100 0 L 100 100 L 50 50 L 0 0 Z");
        let mut p = parse("M 0 0 C 0 100 100 100 100 0");
        insert_anchor(&mut p, r(0), 0.5).unwrap();
        assert_eq!(svg(&p), "M 0 0 C 0 50 25 75 50 75 C 75 75 100 50 100 0");
        let (at, t, _) = nearest_segment(&p, Point::new(50.0, 80.0), 10.0).unwrap();
        assert!(at == r(0) && (t - 1.0).abs() < 1e-3 || at == r(1) && t.abs() < 1e-3, "{at:?} {t}");
        assert!(nearest_segment(&p, Point::new(50.0, 0.0), 10.0).is_none());
    }

    #[test]
    fn delete_joins_neighbors_and_empties() {
        let mut p = parse("M 0 0 L 100 0 L 100 100 L 0 0 Z");
        assert_eq!(delete_anchors(&mut p, &[r(1)]), Deleted::Some);
        assert_eq!(svg(&p), "M 0 0 L 100 100");
        assert_eq!(delete_anchors(&mut p, &[r(0)]), Deleted::Empty);
        let mut p = parse("M 0 0 L 10 0 Z M 20 20 L 30 20 L 30 30");
        assert_eq!(p[0].len(), 2);
        delete_anchors(&mut p, &[r(0)]);
        assert_eq!(svg(&p), "M 20 20 L 30 20 L 30 30");
    }

    #[test]
    fn toggle_smooth_and_back() {
        let mut p = parse("M 0 0 L 100 0 L 200 0");
        toggle_smooth(&mut p, r(1));
        let a = *get(&p, r(1)).unwrap();
        assert_eq!((a.handle_in, a.handle_out), (Some(Point::new(100.0 - 100.0 / 3.0, 0.0)), Some(Point::new(100.0 + 100.0 / 3.0, 0.0))));
        toggle_smooth(&mut p, r(1));
        assert_eq!(svg(&p), "M 0 0 L 100 0 L 200 0");
    }

    fn pt(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn selection_set_and_marquee() {
        let p = parse("M 0 0 L 100 0 L 100 100 L 0 100");
        let mut sel = vec![];
        assert!(toggle_selected(&mut sel, r(1)));
        assert!(toggle_selected(&mut sel, r(2)));
        assert!(!toggle_selected(&mut sel, r(1)));
        assert_eq!(sel, vec![r(2)]);
        assert_eq!(anchors_in_rect(&p, Rect::new(-5.0, -5.0, 105.0, 50.0)), vec![r(0), r(1)]);
        assert!(anchors_in_rect(&p, Rect::new(10.0, 10.0, 90.0, 90.0)).is_empty());
        assert_eq!(all_anchors(&p).len(), 4);
        assert_eq!(anchor_targets(&p, &[r(0), r(3)]).len(), 2);
    }

    #[test]
    fn moving_several_anchors_and_shared_handles() {
        let mut p = parse("M 0 0 C 10 0 90 0 100 0 L 100 100");
        move_anchors(&mut p, &[r(0), r(1)], Vec2::new(5.0, 5.0));
        assert_eq!(svg(&p), "M 5 5 C 15 5 95 5 105 5 L 100 100");
        // Selecting two neighbors shows each facing handle once.
        let v = visible_handles(&p, &[r(0), r(1)]);
        assert_eq!(v.len(), 2, "{v:?}");
    }

    #[test]
    fn deleting_several_anchors_collapses_subpaths() {
        let mut p = parse("M 0 0 L 10 0 L 20 0 L 30 0 L 40 0");
        assert_eq!(delete_anchors(&mut p, &[r(3), r(1)]), Deleted::Some);
        assert_eq!(svg(&p), "M 0 0 L 20 0 L 40 0");
        // A subpath left with one point disappears; the other stays.
        let mut p = parse("M 0 0 L 10 0 L 20 0 M 50 50 L 60 60");
        let s1 = |index| PointRef { path: 0, sub: 1, index };
        delete_anchors(&mut p, &[r(0), r(1), s1(1)]);
        assert_eq!(p[0].len(), 0, "{p:?}");
        assert_eq!(delete_anchors(&mut p, &[]), Deleted::Empty);
        // Everything selected: the layer goes.
        let mut p = parse("M 0 0 L 10 0 L 20 0");
        let all = all_anchors(&p);
        assert_eq!(delete_anchors(&mut p, &all), Deleted::Empty);
        // A closed triangle losing one corner becomes a plain line.
        let mut p = parse("M 0 0 L 100 0 L 100 100 Z");
        delete_anchors(&mut p, &[r(2)]);
        assert!(!p[0][0].closed);
    }

    #[test]
    fn pen_continues_from_either_end_and_closes() {
        let p = parse("M 0 0 L 100 0 L 100 100");
        let id = NodeId::ROOT;
        assert_eq!(endpoint_at(&p, pt(2.0, 1.0), 5.0), Some(r(0)));
        assert_eq!(endpoint_at(&p, pt(100.0, 98.0), 5.0), Some(r(2)));
        assert_eq!(endpoint_at(&p, pt(100.0, 0.0), 5.0), None, "middle points aren't endpoints");
        // From the last point: new points append.
        let mut pen = begin_continue(&p, r(2), id).unwrap();
        pen.press(pt(0.0, 100.0), false);
        pen.release();
        let mut q = p.clone();
        assert!(apply_pen(&mut q, &pen));
        assert_eq!(svg(&q), "M 0 0 L 100 0 L 100 100 L 0 100");
        // From the first point: new points go before it, direction is kept.
        let mut pen = begin_continue(&p, r(0), id).unwrap();
        pen.press(pt(-50.0, 0.0), false);
        pen.release();
        let mut q = p.clone();
        assert!(apply_pen(&mut q, &pen));
        assert_eq!(svg(&q), "M -50 0 L 0 0 L 100 0 L 100 100");
        // Clicking the other end closes the path.
        let mut pen = begin_continue(&p, r(2), id).unwrap();
        pen.press(pt(0.0, 0.0), true);
        assert!(pen.release());
        let mut q = p.clone();
        assert!(apply_pen(&mut q, &pen));
        assert_eq!(svg(&q), "M 0 0 L 100 0 L 100 100 L 0 0 Z");
        // Curved handles survive being reversed and restored.
        let c = parse("M 0 0 C 0 50 50 100 100 100");
        let pen = begin_continue(&c, r(0), id).unwrap();
        assert_eq!(pen.anchors[0].p, pt(100.0, 100.0));
        let mut q = c.clone();
        assert!(apply_pen(&mut q, &pen));
        assert_eq!(q, c);
        // Closed subpaths can't be continued.
        assert!(begin_continue(&parse("M 0 0 L 10 0 L 10 10 Z"), r(0), id).is_none());
    }

    #[test]
    fn pen_starts_a_new_subpath() {
        let mut p = parse("M 0 0 L 10 0");
        let mut pen = begin_new_subpath(NodeId::ROOT, 0);
        assert!(!pen.can_finish());
        pen.press(pt(20.0, 20.0), false);
        pen.release();
        pen.press(pt(30.0, 20.0), false);
        pen.release();
        assert!(apply_pen(&mut p, &pen));
        assert_eq!(svg(&p), "M 0 0 L 10 0 M 20 20 L 30 20");
    }

    #[test]
    fn bending_a_segment_passes_through_the_pointer() {
        let mut p = parse("M 0 0 L 100 0");
        bend_segment(&mut p, r(0), 0.5, pt(50.0, 30.0));
        let s = seg(&p, r(0)).unwrap();
        let m = s.eval(0.5);
        assert!((m.x - 50.0).abs() < 1e-9 && (m.y - 30.0).abs() < 1e-9, "{m:?}");
        // Ends stay put.
        assert_eq!((get(&p, r(0)).unwrap().p, get(&p, r(1)).unwrap().p), (pt(0.0, 0.0), pt(100.0, 0.0)));
        // Bending an existing curve works from its current shape.
        let mut p = parse("M 0 0 C 0 50 100 50 100 0");
        bend_segment(&mut p, r(0), 0.5, pt(50.0, 10.0));
        let m = seg(&p, r(0)).unwrap().eval(0.5);
        assert!((m.y - 10.0).abs() < 1e-9, "{m:?}");
    }
}
