//! Snapping to nearby layers' edges and centers, with smart guides.

use kurbo::{Point, Rect};

/// A guide line in page coordinates: vertical lines sit at x = `pos` and
/// span y from `from` to `to` (horizontal lines the other way round).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub vertical: bool,
    pub pos: f64,
    pub from: f64,
    pub to: f64,
}

fn xs(r: Rect) -> [f64; 3] {
    [r.x0, r.center().x, r.x1]
}

fn ys(r: Rect) -> [f64; 3] {
    [r.y0, r.center().y, r.y1]
}

/// Best correction (≤ `tol`) bringing any of `moving` onto any of the targets' values.
fn best(moving: &[f64], targets: impl Iterator<Item = f64> + Clone, tol: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for m in moving {
        for t in targets.clone() {
            let d = t - m;
            if d.abs() <= tol && best.is_none_or(|b| d.abs() < b.abs()) {
                best = Some(d);
            }
        }
    }
    best
}

fn guides_for(r: Rect, targets: &[Rect]) -> Vec<Guide> {
    let mut out = vec![];
    for t in targets {
        for x in xs(r) {
            if xs(*t).iter().any(|tx| (tx - x).abs() < 0.01) {
                out.push(Guide { vertical: true, pos: x, from: r.y0.min(t.y0), to: r.y1.max(t.y1) });
            }
        }
        for y in ys(r) {
            if ys(*t).iter().any(|ty| (ty - y).abs() < 0.01) {
                out.push(Guide { vertical: false, pos: y, from: r.x0.min(t.x0), to: r.x1.max(t.x1) });
            }
        }
    }
    out
}

/// Snaps a moving rectangle. Returns the (dx, dy) correction and guides.
pub fn snap_rect(moving: Rect, targets: &[Rect], tol: f64) -> (f64, f64, Vec<Guide>) {
    let dx = best(&xs(moving), targets.iter().flat_map(|t| xs(*t)), tol).unwrap_or(0.0);
    let dy = best(&ys(moving), targets.iter().flat_map(|t| ys(*t)), tol).unwrap_or(0.0);
    let snapped = moving + kurbo::Vec2::new(dx, dy);
    (dx, dy, guides_for(snapped, targets))
}

/// Snaps a point (e.g. a corner being dragged). Returns the snapped point and guides.
pub fn snap_point(p: Point, targets: &[Rect], tol: f64) -> (Point, Vec<Guide>) {
    let dx = best(&[p.x], targets.iter().flat_map(|t| xs(*t)), tol).unwrap_or(0.0);
    let dy = best(&[p.y], targets.iter().flat_map(|t| ys(*t)), tol).unwrap_or(0.0);
    let q = Point::new(p.x + dx, p.y + dy);
    let r = Rect::from_points(q, q);
    (q, guides_for(r, targets))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_left_edge_and_center() {
        let target = Rect::new(100.0, 0.0, 200.0, 50.0);
        let moving = Rect::new(103.0, 100.0, 133.0, 130.0);
        let (dx, dy, guides) = snap_rect(moving, &[target], 5.0);
        assert_eq!((dx, dy), (-3.0, 0.0));
        assert!(guides.iter().any(|g| g.vertical && g.pos == 100.0 && g.from == 0.0 && g.to == 130.0));
    }

    #[test]
    fn no_snap_beyond_tolerance() {
        let (dx, dy, g) = snap_rect(Rect::new(0.0, 0.0, 10.0, 10.0), &[Rect::new(50.0, 50.0, 60.0, 60.0)], 5.0);
        assert_eq!((dx, dy), (0.0, 0.0));
        assert!(g.is_empty());
    }

    #[test]
    fn snaps_point_to_center() {
        let (p, g) = snap_point(Point::new(148.0, 10.0), &[Rect::new(100.0, 0.0, 200.0, 50.0)], 5.0);
        assert_eq!(p, Point::new(150.0, 10.0));
        assert!(!g.is_empty());
    }
}
