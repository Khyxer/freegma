//! On-canvas editing of paint geometry: gradient handles and image crop.
//! Pure math (no UI), so it can be tested without a mouse. Everything here
//! works in the layer's local pixel space (`w` x `h`); the editor maps the
//! pointer into it with the layer's page transform.
//!
//! Gradients: `gradient_transform` maps the normalized box to gradient space
//! (linear: (0, .5) -> (1, .5); radial/angular/diamond: center (.5, .5), the
//! x axis end (1, .5) and the y axis end (.5, 1)). The handles are those
//! gradient-space points taken back into the box.
//!
//! Crop: `image_transform` maps the box to the image's unit square, so the
//! image's rectangle in the layer is the unit square through its inverse.

use fg_model::{Color, ColorStop, Paint, Transform};
use kurbo::{Affine, Point, Vec2};

fn to_affine(t: &Transform) -> Affine {
    Affine::new([t[0][0], t[1][0], t[0][1], t[1][1], t[0][2], t[1][2]])
}

fn from_affine(a: Affine) -> Option<Transform> {
    let c = a.as_coeffs();
    if !a.determinant().is_normal() || c.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let r = |v: f64| (v * 1e9).round() / 1e9 + 0.0;
    Some([[r(c[0]), r(c[2]), r(c[4])], [r(c[1]), r(c[3]), r(c[5])]])
}

// ---- Gradients -----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradKind {
    Linear,
    Radial,
    Angular,
    Diamond,
}

impl GradKind {
    pub fn of(paint: &Paint) -> Option<Self> {
        match paint {
            Paint::GradientLinear(_) => Some(Self::Linear),
            Paint::GradientRadial(_) => Some(Self::Radial),
            Paint::GradientAngular(_) => Some(Self::Angular),
            Paint::GradientDiamond(_) => Some(Self::Diamond),
            _ => None,
        }
    }

    /// Whether stop positions run along the start → end line (not for angular gradients).
    pub fn stops_on_line(self) -> bool {
        self != Self::Angular
    }

    fn has_width(self) -> bool {
        self != Self::Linear
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradHandle {
    /// Linear: where the gradient starts; others: the center (moves everything).
    Start,
    /// Linear: where it ends; others: the end of the x axis (radius, rotation).
    End,
    /// Radial family: the end of the y axis (width of the ellipse).
    Width,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradHandles {
    pub start: Point,
    pub end: Point,
    pub width: Option<Point>,
}

/// Gradient space → local pixels.
fn grad_to_px(t: &Transform, w: f64, h: f64) -> Option<Affine> {
    let inv = to_affine(t);
    if !inv.determinant().is_normal() {
        return None;
    }
    Some(Affine::scale_non_uniform(w, h) * inv.inverse())
}

/// Handle positions in local pixels.
pub fn grad_handles(t: &Transform, kind: GradKind, w: f64, h: f64) -> Option<GradHandles> {
    let g = grad_to_px(t, w, h)?;
    let (s, e) = if kind == GradKind::Linear { (Point::new(0.0, 0.5), Point::new(1.0, 0.5)) } else { (Point::new(0.5, 0.5), Point::new(1.0, 0.5)) };
    Some(GradHandles { start: g * s, end: g * e, width: kind.has_width().then(|| g * Point::new(0.5, 1.0)) })
}

/// Builds the transform from the gradient-space axes in local pixels.
fn from_axes(o: Point, ex: Vec2, ey: Vec2, w: f64, h: f64) -> Option<Transform> {
    let g = Affine::new([ex.x, ex.y, ey.x, ey.y, o.x, o.y]);
    if !g.determinant().is_normal() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    from_affine((Affine::scale_non_uniform(1.0 / w, 1.0 / h) * g).inverse())
}

fn rot90(v: Vec2) -> Vec2 {
    Vec2::new(-v.y, v.x)
}

fn cmul(a: Vec2, b: Vec2) -> Vec2 {
    Vec2::new(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x)
}

fn cdiv(a: Vec2, b: Vec2) -> Option<Vec2> {
    let d = b.x * b.x + b.y * b.y;
    (d > 1e-12).then(|| Vec2::new((a.x * b.x + a.y * b.y) / d, (a.y * b.x - a.x * b.y) / d))
}

/// The transform after dragging `which` to `to` (local pixels), starting from `t`.
pub fn drag_grad(t: &Transform, kind: GradKind, w: f64, h: f64, which: GradHandle, to: Point) -> Option<Transform> {
    let g = grad_to_px(t, w, h)?;
    let [ex0, ex1, ey0, ey1, ..] = g.as_coeffs();
    let (ex, ey) = (Vec2::new(ex0, ex1), Vec2::new(ey0, ey1));
    let hd = grad_handles(t, kind, w, h)?;
    if kind == GradKind::Linear {
        let (p0, p1) = match which {
            GradHandle::Start => (to, hd.end),
            GradHandle::End => (hd.start, to),
            GradHandle::Width => return None,
        };
        let nx = p1 - p0;
        if nx.hypot() < 1e-6 {
            return None;
        }
        // Linear gradients ignore the y axis: keep it perpendicular, with the old ratio.
        let ratio = ey.hypot() / ex.hypot();
        let sign = if ex.cross(ey) < 0.0 { -1.0 } else { 1.0 };
        let ny = rot90(nx) * (ratio * sign);
        // Gradient space (0, .5) is the start: O = p0 - ey / 2.
        return from_axes(p0 - ny * 0.5, nx, ny, w, h);
    }
    let c = hd.start;
    let (nex, ney, nc) = match which {
        GradHandle::Start => {
            let d = to - c;
            (ex, ey, c + d)
        }
        GradHandle::End => {
            let nex = (to - c) * 2.0;
            if nex.hypot() < 1e-6 {
                return None;
            }
            // Rotate and scale the whole ellipse, keeping its shape.
            let z = cdiv(nex, ex)?;
            (nex, cmul(z, ey), c)
        }
        GradHandle::Width => {
            let dir = ey / ey.hypot();
            let amount = (to - c).dot(dir) * 2.0;
            if amount.abs() < 1e-6 {
                return None;
            }
            (ex, dir * amount, c)
        }
    };
    from_axes(nc - nex * 0.5 - ney * 0.5, nex, ney, w, h)
}

/// Local position of the stop at `pos` along the line.
pub fn stop_point(h: &GradHandles, pos: f64) -> Point {
    h.start + (h.end - h.start) * pos
}

/// Projection of `p` on the line a→b: (position along it, 0 at a and 1 at b; distance to the line).
pub fn project(a: Point, b: Point, p: Point) -> (f64, f64) {
    let d = b - a;
    let len2 = d.hypot2();
    if len2 < 1e-12 {
        return (0.0, (p - a).hypot());
    }
    let t = (p - a).dot(d) / len2;
    (t, (p - (a + d * t)).hypot())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradHit {
    Handle(GradHandle),
    Stop(usize),
    /// Empty part of the line, at this position: a click adds a stop.
    Line(f64),
}

/// What the pointer is over; handles win over stops, stops over the line.
pub fn grad_hit(kind: GradKind, hd: &GradHandles, stops: &[ColorStop], p: Point, r: f64) -> Option<GradHit> {
    if hd.start.distance(p) <= r {
        return Some(GradHit::Handle(GradHandle::Start));
    }
    if hd.end.distance(p) <= r {
        return Some(GradHit::Handle(GradHandle::End));
    }
    if hd.width.is_some_and(|w| w.distance(p) <= r) {
        return Some(GradHit::Handle(GradHandle::Width));
    }
    if !kind.stops_on_line() {
        return None;
    }
    let near = stops
        .iter()
        .enumerate()
        .map(|(i, s)| (i, stop_point(hd, s.position).distance(p)))
        .filter(|(_, d)| *d <= r)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((i, _)) = near {
        return Some(GradHit::Stop(i));
    }
    let (t, d) = project(hd.start, hd.end, p);
    (d <= r && (0.0..=1.0).contains(&t)).then_some(GradHit::Line(t))
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }
}

/// The gradient's color at `pos`.
pub fn color_at(stops: &[ColorStop], pos: f64) -> Color {
    let mut s = stops.to_vec();
    s.sort_by(|a, b| a.position.total_cmp(&b.position));
    match (s.first(), s.last()) {
        (Some(f), _) if pos <= f.position => f.color,
        (_, Some(l)) if pos >= l.position => l.color,
        (Some(_), Some(_)) => {
            let w = s.windows(2).find(|w| pos >= w[0].position && pos <= w[1].position).expect("inside the range");
            let span = w[1].position - w[0].position;
            let t = if span > 1e-9 { ((pos - w[0].position) / span) as f32 } else { 0.0 };
            lerp_color(w[0].color, w[1].color, t)
        }
        _ => Color::BLACK,
    }
}

/// Adds a stop at `pos` (colored as the gradient is there) and returns its index.
pub fn add_stop(stops: &mut Vec<ColorStop>, pos: f64) -> usize {
    let pos = pos.clamp(0.0, 1.0);
    let color = color_at(stops, pos);
    stops.push(ColorStop { position: pos, color });
    stops.len() - 1
}

/// Removes stop `i`, keeping at least two. Later indices shift down by one.
pub fn remove_stop(stops: &mut Vec<ColorStop>, i: usize) -> bool {
    if stops.len() <= 2 || i >= stops.len() {
        return false;
    }
    stops.remove(i);
    true
}

/// Moves stop `i` to `pos` (clamped to 0..1).
pub fn move_stop(stops: &mut [ColorStop], i: usize, pos: f64) {
    if let Some(s) = stops.get_mut(i) {
        s.position = (pos.clamp(0.0, 1.0) * 1e4).round() / 1e4;
    }
}

// ---- Image crop ----------------------------------------------------------------------

/// Image unit square → local pixels.
pub fn crop_matrix(t: &Transform, w: f64, h: f64) -> Option<Affine> {
    let m = to_affine(t);
    m.determinant().is_normal().then(|| Affine::scale_non_uniform(w, h) * m.inverse())
}

/// The `image_transform` for an image placed by `i` (see `crop_matrix`).
pub fn crop_transform(i: Affine, w: f64, h: f64) -> Option<Transform> {
    if !i.determinant().is_normal() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    from_affine(i.inverse() * Affine::scale_non_uniform(w, h))
}

/// Position on the image's rectangle, as fractions of its width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropHandle {
    pub fx: f64,
    pub fy: f64,
}

pub const CROP_HANDLES: [CropHandle; 8] = [
    CropHandle { fx: 0.0, fy: 0.0 },
    CropHandle { fx: 0.5, fy: 0.0 },
    CropHandle { fx: 1.0, fy: 0.0 },
    CropHandle { fx: 1.0, fy: 0.5 },
    CropHandle { fx: 1.0, fy: 1.0 },
    CropHandle { fx: 0.5, fy: 1.0 },
    CropHandle { fx: 0.0, fy: 1.0 },
    CropHandle { fx: 0.0, fy: 0.5 },
];

/// Corners of the image's rectangle (top-left, top-right, bottom-right, bottom-left), local pixels.
pub fn crop_corners(t: &Transform, w: f64, h: f64) -> Option<[Point; 4]> {
    let i = crop_matrix(t, w, h)?;
    Some([i * Point::new(0.0, 0.0), i * Point::new(1.0, 0.0), i * Point::new(1.0, 1.0), i * Point::new(0.0, 1.0)])
}

pub fn crop_handle_point(t: &Transform, w: f64, h: f64, hd: CropHandle) -> Option<Point> {
    Some(crop_matrix(t, w, h)? * Point::new(hd.fx, hd.fy))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropHit {
    Handle(CropHandle),
    /// Inside the image: dragging moves it.
    Inside,
}

pub fn crop_hit(t: &Transform, w: f64, h: f64, p: Point, r: f64) -> Option<CropHit> {
    let i = crop_matrix(t, w, h)?;
    let hd = CROP_HANDLES
        .iter()
        .map(|hd| (*hd, (i * Point::new(hd.fx, hd.fy)).distance(p)))
        .filter(|(_, d)| *d <= r)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((hd, _)) = hd {
        return Some(CropHit::Handle(hd));
    }
    let q = i.inverse() * p;
    ((0.0..=1.0).contains(&q.x) && (0.0..=1.0).contains(&q.y)).then_some(CropHit::Inside)
}

/// Moves the image by `delta` (local pixels).
pub fn crop_move(t: &Transform, w: f64, h: f64, delta: Vec2) -> Option<Transform> {
    crop_transform(Affine::translate(delta) * crop_matrix(t, w, h)?, w, h)
}

/// Resizes the image dragging `hd` to `to`, the opposite side staying put. Proportional
/// (uniform scale) unless `free`.
pub fn crop_resize(t: &Transform, w: f64, h: f64, hd: CropHandle, to: Point, free: bool) -> Option<Transform> {
    let i = crop_matrix(t, w, h)?;
    let (a, hp) = (i * Point::new(1.0 - hd.fx, 1.0 - hd.fy), i * Point::new(hd.fx, hd.fy));
    let next = if free {
        let q = i.inverse() * to;
        let range = |f: f64, q: f64| if f == 0.5 { (0.0, 1.0) } else { (q.min(1.0 - f), q.max(1.0 - f)) };
        let ((x0, x1), (y0, y1)) = (range(hd.fx, q.x), range(hd.fy, q.y));
        if x1 - x0 < 1e-4 || y1 - y0 < 1e-4 {
            return None;
        }
        i * Affine::translate((x0, y0)) * Affine::scale_non_uniform(x1 - x0, y1 - y0)
    } else {
        let d = hp - a;
        let s = (to - a).dot(d) / d.hypot2();
        if !s.is_finite() || s < 1e-3 {
            return None;
        }
        Affine::translate(a.to_vec2()) * Affine::scale(s) * Affine::translate(-a.to_vec2()) * i
    };
    crop_transform(next, w, h)
}

// ---- Overlay -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkerShape {
    Dot,
    Square,
    /// A gradient stop: its color as 0xRRGGBB.
    Swatch(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    pub p: Point,
    pub shape: MarkerShape,
    pub selected: bool,
}

/// What the canvas draws while a paint is being edited (page coordinates once mapped).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintOverlay {
    pub lines: Vec<(Point, Point)>,
    /// Closed outline (the image's rectangle).
    pub outline: Vec<Point>,
    pub markers: Vec<Marker>,
}

impl PaintOverlay {
    /// Maps every point through `t` (layer → page).
    pub fn map(mut self, t: Affine) -> Self {
        for (a, b) in &mut self.lines {
            (*a, *b) = (t * *a, t * *b);
        }
        for p in &mut self.outline {
            *p = t * *p;
        }
        for m in &mut self.markers {
            m.p = t * m.p;
        }
        self
    }
}

fn rgb_of(c: Color) -> u32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
}

pub fn grad_overlay(t: &Transform, kind: GradKind, stops: &[ColorStop], selected: Option<usize>, w: f64, h: f64) -> Option<PaintOverlay> {
    let hd = grad_handles(t, kind, w, h)?;
    let mut o = PaintOverlay { lines: vec![(hd.start, hd.end)], ..Default::default() };
    if let Some(wp) = hd.width {
        o.lines.push((hd.start, wp));
        o.markers.push(Marker { p: wp, shape: MarkerShape::Dot, selected: false });
    }
    o.markers.push(Marker { p: hd.start, shape: MarkerShape::Dot, selected: false });
    o.markers.push(Marker { p: hd.end, shape: MarkerShape::Dot, selected: false });
    if kind.stops_on_line() {
        for (i, s) in stops.iter().enumerate() {
            o.markers.push(Marker { p: stop_point(&hd, s.position), shape: MarkerShape::Swatch(rgb_of(s.color)), selected: selected == Some(i) });
        }
    }
    Some(o)
}

pub fn crop_overlay(t: &Transform, w: f64, h: f64) -> Option<PaintOverlay> {
    let c = crop_corners(t, w, h)?;
    let mut o = PaintOverlay { outline: c.to_vec(), ..Default::default() };
    for hd in CROP_HANDLES {
        o.markers.push(Marker { p: crop_handle_point(t, w, h, hd)?, shape: MarkerShape::Square, selected: false });
    }
    Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 200.0;
    const H: f64 = 80.0;

    fn close(a: &Transform, b: &Transform) {
        for i in 0..2 {
            for j in 0..3 {
                assert!((a[i][j] - b[i][j]).abs() < 1e-6, "{a:?} != {b:?}");
            }
        }
    }

    /// A rotated gradient whose axes are perpendicular in pixels.
    fn rotated(angle: f64, rx: f64, ry: f64, c: Point) -> Transform {
        let ex = Vec2::new(angle.cos(), angle.sin()) * rx;
        let ey = Vec2::new(-angle.sin(), angle.cos()) * ry;
        from_axes(c - ex * 0.5 - ey * 0.5, ex, ey, W, H).unwrap()
    }

    #[test]
    fn identity_linear_handles_span_the_box() {
        let hd = grad_handles(&fg_model::IDENTITY, GradKind::Linear, W, H).unwrap();
        assert!(hd.start.distance(Point::new(0.0, 40.0)) < 1e-9);
        assert!(hd.end.distance(Point::new(200.0, 40.0)) < 1e-9);
        assert!(hd.width.is_none());
    }

    #[test]
    fn dragging_a_handle_to_itself_keeps_the_transform() {
        let t = rotated(0.6, 120.0, 50.0, Point::new(90.0, 35.0));
        for kind in [GradKind::Radial, GradKind::Angular, GradKind::Diamond] {
            let hd = grad_handles(&t, kind, W, H).unwrap();
            for (which, p) in [(GradHandle::Start, hd.start), (GradHandle::End, hd.end), (GradHandle::Width, hd.width.unwrap())] {
                close(&drag_grad(&t, kind, W, H, which, p).unwrap(), &t);
            }
        }
        let hd = grad_handles(&t, GradKind::Linear, W, H).unwrap();
        close(&drag_grad(&t, GradKind::Linear, W, H, GradHandle::Start, hd.start).unwrap(), &t);
        close(&drag_grad(&t, GradKind::Linear, W, H, GradHandle::End, hd.end).unwrap(), &t);
        // Also for the identity in a non-square box.
        let id = fg_model::IDENTITY;
        let hd = grad_handles(&id, GradKind::Linear, W, H).unwrap();
        close(&drag_grad(&id, GradKind::Linear, W, H, GradHandle::End, hd.end).unwrap(), &id);
    }

    #[test]
    fn dragged_handles_end_up_where_the_pointer_is() {
        let t = rotated(-0.9, 100.0, 60.0, Point::new(100.0, 40.0));
        let to = Point::new(150.0, 10.0);
        let n = drag_grad(&t, GradKind::Linear, W, H, GradHandle::End, to).unwrap();
        let hd = grad_handles(&n, GradKind::Linear, W, H).unwrap();
        assert!(hd.end.distance(to) < 1e-6);
        assert!(hd.start.distance(grad_handles(&t, GradKind::Linear, W, H).unwrap().start) < 1e-6);
        let n = drag_grad(&t, GradKind::Radial, W, H, GradHandle::End, to).unwrap();
        let hd = grad_handles(&n, GradKind::Radial, W, H).unwrap();
        assert!(hd.end.distance(to) < 1e-6);
        // The center stays, the ellipse keeps its shape (width scales with the radius).
        let old = grad_handles(&t, GradKind::Radial, W, H).unwrap();
        assert!(hd.start.distance(old.start) < 1e-6);
        let ratio = |h: &GradHandles| (h.width.unwrap() - h.start).hypot() / (h.end - h.start).hypot();
        assert!((ratio(&hd) - ratio(&old)).abs() < 1e-6);
        // Moving the center moves everything.
        let n = drag_grad(&t, GradKind::Radial, W, H, GradHandle::Start, Point::new(20.0, 20.0)).unwrap();
        let moved = grad_handles(&n, GradKind::Radial, W, H).unwrap();
        let d = Point::new(20.0, 20.0) - old.start;
        assert!(moved.end.distance(old.end + d) < 1e-6);
        assert!(moved.width.unwrap().distance(old.width.unwrap() + d) < 1e-6);
    }

    #[test]
    fn width_handle_only_scales_the_minor_axis() {
        let t = rotated(0.3, 100.0, 40.0, Point::new(100.0, 40.0));
        let old = grad_handles(&t, GradKind::Radial, W, H).unwrap();
        let dir = (old.width.unwrap() - old.start).normalize();
        let to = old.start + dir * 60.0 + Vec2::new(dir.y, -dir.x) * 15.0;
        let n = drag_grad(&t, GradKind::Radial, W, H, GradHandle::Width, to).unwrap();
        let hd = grad_handles(&n, GradKind::Radial, W, H).unwrap();
        assert!(hd.end.distance(old.end) < 1e-6);
        assert!(((hd.width.unwrap() - hd.start).hypot() - 60.0).abs() < 1e-6);
    }

    #[test]
    fn projection_and_hits() {
        let (t, d) = project(Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(4.0, 3.0));
        assert!((t - 0.4).abs() < 1e-9 && (d - 3.0).abs() < 1e-9);
        let hd = grad_handles(&fg_model::IDENTITY, GradKind::Linear, W, H).unwrap();
        let stops = [ColorStop { position: 0.0, color: Color::BLACK }, ColorStop { position: 1.0, color: Color::WHITE }];
        let r = 6.0;
        assert_eq!(grad_hit(GradKind::Linear, &hd, &stops, Point::new(2.0, 41.0), r), Some(GradHit::Handle(GradHandle::Start)));
        match grad_hit(GradKind::Linear, &hd, &stops, Point::new(100.0, 43.0), r) {
            Some(GradHit::Line(t)) => assert!((t - 0.5).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
        assert_eq!(grad_hit(GradKind::Linear, &hd, &stops, Point::new(100.0, 70.0), r), None);
        // Angular gradients have no stops on the line.
        assert_eq!(grad_hit(GradKind::Angular, &hd, &stops, Point::new(100.0, 40.0), r), None);
    }

    #[test]
    fn stop_editing() {
        let mut stops = vec![ColorStop { position: 0.0, color: Color::BLACK }, ColorStop { position: 1.0, color: Color::WHITE }];
        let i = add_stop(&mut stops, 0.5);
        assert_eq!(i, 2);
        assert!((stops[i].color.r - 0.5).abs() < 1e-6);
        move_stop(&mut stops, i, 1.7);
        assert_eq!(stops[i].position, 1.0);
        assert!(remove_stop(&mut stops, i));
        assert!(!remove_stop(&mut stops, 0), "keeps at least two stops");
        assert_eq!(stops.len(), 2);
    }

    #[test]
    fn crop_round_trip_rotated_non_square() {
        // A rotated placement of the image inside a 200x80 layer.
        let i = Affine::translate((30.0, -10.0)) * Affine::rotate(0.4) * Affine::scale_non_uniform(180.0, 90.0);
        let t = crop_transform(i, W, H).unwrap();
        let back = crop_matrix(&t, W, H).unwrap();
        for (a, b) in i.as_coeffs().iter().zip(back.as_coeffs()) {
            assert!((a - b).abs() < 1e-6);
        }
        close(&crop_transform(back, W, H).unwrap(), &t);
        // Identity shows the whole image stretched over the box.
        let c = crop_corners(&fg_model::IDENTITY, W, H).unwrap();
        assert!(c[0].distance(Point::new(0.0, 0.0)) < 1e-9 && c[2].distance(Point::new(W, H)) < 1e-9);
    }

    #[test]
    fn crop_move_and_resize() {
        let i = Affine::translate((10.0, 5.0)) * Affine::rotate(0.5) * Affine::scale_non_uniform(120.0, 60.0);
        let t = crop_transform(i, W, H).unwrap();
        let before = crop_corners(&t, W, H).unwrap();
        let moved = crop_corners(&crop_move(&t, W, H, Vec2::new(7.0, -3.0)).unwrap(), W, H).unwrap();
        for k in 0..4 {
            assert!(moved[k].distance(before[k] + Vec2::new(7.0, -3.0)) < 1e-6);
        }
        // Proportional corner resize: the opposite corner stays, the corner follows the pointer.
        let corner = CropHandle { fx: 1.0, fy: 1.0 };
        let to = before[2] + (before[2] - before[0]) * 0.5;
        let n = crop_corners(&crop_resize(&t, W, H, corner, to, false).unwrap(), W, H).unwrap();
        assert!(n[0].distance(before[0]) < 1e-6);
        assert!(n[2].distance(to) < 1e-6);
        let (wa, ha) = ((before[1] - before[0]).hypot(), (before[3] - before[0]).hypot());
        let (wb, hb) = ((n[1] - n[0]).hypot(), (n[3] - n[0]).hypot());
        assert!((wa / ha - wb / hb).abs() < 1e-6);
        // Free edge resize moves only that edge.
        let edge = CropHandle { fx: 1.0, fy: 0.5 };
        let to = before[1].lerp(before[2], 0.5) + (before[1] - before[0]) * 0.25;
        let n = crop_corners(&crop_resize(&t, W, H, edge, to, true).unwrap(), W, H).unwrap();
        assert!(n[0].distance(before[0]) < 1e-6 && n[3].distance(before[3]) < 1e-6);
        assert!(((n[1] - n[0]).hypot() - wa * 1.25).abs() < 1e-6);
        assert!(((n[3] - n[0]).hypot() - ha).abs() < 1e-6);
        // Hits: handle first, then the inside.
        let p = crop_handle_point(&t, W, H, corner).unwrap();
        assert_eq!(crop_hit(&t, W, H, p + Vec2::new(1.0, 1.0), 6.0), Some(CropHit::Handle(corner)));
        let mid = before[0].midpoint(before[2]);
        assert_eq!(crop_hit(&t, W, H, mid, 6.0), Some(CropHit::Inside));
        assert_eq!(crop_hit(&t, W, H, Point::new(-500.0, -500.0), 6.0), None);
    }

    #[test]
    fn overlays_have_the_expected_markers() {
        let stops = [ColorStop { position: 0.0, color: Color::BLACK }, ColorStop { position: 1.0, color: Color::WHITE }];
        let o = grad_overlay(&fg_model::IDENTITY, GradKind::Radial, &stops, Some(1), W, H).unwrap();
        assert_eq!(o.markers.len(), 3 + 2);
        assert!(o.markers.last().unwrap().selected);
        let o = crop_overlay(&fg_model::IDENTITY, W, H).unwrap();
        assert_eq!((o.outline.len(), o.markers.len()), (4, 8));
        let mapped = o.map(Affine::translate((10.0, 0.0)));
        assert!((mapped.outline[0].x - 10.0).abs() < 1e-9);
    }
}
