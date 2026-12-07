//! Rulers along the canvas edges (Shift+R) and page guides: drag from a ruler
//! to create one, drag a guide to move it, drop it on a ruler to delete it.

use crate::editor::{Drag, Editor};
use crate::theme::*;
use fg_model::{Guide, GuideAxis, NodeId};
use fg_render::Camera;
use gpui::{Bounds, Context, CursorStyle, MouseDownEvent, Pixels, Point, SharedString, Window, point, px, rgb, size};
use kurbo::Rect;
use serde_json::json;

/// Ruler thickness in pixels.
pub(crate) const RULER: f32 = 20.0;
const GUIDE_COLOR: u32 = 0xf24822;
/// Guide hit distance in pixels.
const GUIDE_HIT: f64 = 3.0;

/// Page units between labeled ticks: 1, 2 or 5 × 10^k, at least ~60 px apart.
pub(crate) fn tick_step(zoom: f64) -> f64 {
    let min = 60.0 / zoom.max(1e-6);
    let mut k = 10f64.powf(min.log10().floor());
    loop {
        for m in [1.0, 2.0, 5.0] {
            if k * m >= min {
                return k * m;
            }
        }
        k *= 10.0;
    }
}

fn label(v: f64) -> String {
    if v.fract().abs() < 1e-9 { format!("{}", v as i64) } else { format!("{v:.1}") }
}

fn text(window: &mut Window, s: String, color: u32) -> gpui::ShapedLine {
    let run = gpui::TextRun {
        len: s.len(),
        font: gpui::font(FONT),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(SharedString::from(s), px(9.), &[run], None)
}

/// Snap targets for the guides of a page: rectangles with NaN on the cross
/// axis, so only their position matches (see `snap::best`: NaN never wins).
pub(crate) fn guide_targets(guides: &[Guide]) -> Vec<Rect> {
    guides
        .iter()
        .map(|g| match g.axis {
            GuideAxis::X => Rect::new(g.offset, f64::NAN, g.offset, f64::NAN),
            GuideAxis::Y => Rect::new(f64::NAN, g.offset, f64::NAN, g.offset),
        })
        .collect()
}

/// Guides (plus the one being dragged) as lines across the canvas.
pub(crate) fn paint_guides(guides: &[Guide], dragging: Option<Guide>, camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for g in guides.iter().chain(dragging.iter()) {
            let (x, y) = camera.page_to_screen(g.offset, g.offset);
            let r = match g.axis {
                GuideAxis::X => Bounds::new(point(bounds.origin.x + px(x as f32) - px(0.5), bounds.origin.y), size(px(1.), bounds.size.height)),
                GuideAxis::Y => Bounds::new(point(bounds.origin.x, bounds.origin.y + px(y as f32) - px(0.5)), size(bounds.size.width, px(1.))),
            };
            window.paint_quad(gpui::fill(r, rgb(GUIDE_COLOR)));
        }
        if let Some(g) = dragging {
            // Position pill next to the guide being dragged.
            let (x, y) = camera.page_to_screen(g.offset, g.offset);
            let line = text(window, label((g.offset * 100.0).round() / 100.0), 0xffffff);
            let w = line.width + px(8.);
            let origin = match g.axis {
                GuideAxis::X => point(bounds.origin.x + px(x as f32) + px(4.), bounds.origin.y + px(RULER + 4.)),
                GuideAxis::Y => point(bounds.origin.x + px(RULER + 4.), bounds.origin.y + px(y as f32) + px(4.)),
            };
            window.paint_quad(gpui::fill(Bounds::new(origin, size(w, px(14.))), rgb(GUIDE_COLOR)).corner_radii(px(2.)));
            line.paint(origin + point(px(4.), px(1.)), px(12.), gpui::TextAlign::Left, None, window, cx).ok();
        }
    });
}

/// Top and left rulers, with the selection's extent highlighted.
pub(crate) fn paint_rulers(camera: &Camera, bounds: Bounds<Pixels>, selection: Option<Rect>, window: &mut Window, cx: &mut gpui::App) {
    let (w, h) = (f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64);
    let o = bounds.origin;
    let r = RULER as f64;
    let step = tick_step(camera.zoom);
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        window.paint_quad(gpui::fill(Bounds::new(o, size(bounds.size.width, px(RULER))), rgb(BG_PANEL)));
        window.paint_quad(gpui::fill(Bounds::new(o, size(px(RULER), bounds.size.height)), rgb(BG_PANEL)));
        window.paint_quad(gpui::fill(Bounds::new(o + point(px(0.), px(RULER - 1.)), size(bounds.size.width, px(1.))), rgb(BORDER)));
        window.paint_quad(gpui::fill(Bounds::new(o + point(px(RULER - 1.), px(0.)), size(px(1.), bounds.size.height)), rgb(BORDER)));
        if let Some(s) = selection {
            let (x0, y0) = camera.page_to_screen(s.x0, s.y0);
            let (x1, y1) = camera.page_to_screen(s.x1, s.y1);
            let (x0, x1) = (x0.max(r), x1.min(w));
            let (y0, y1) = (y0.max(r), y1.min(h));
            if x1 > x0 {
                window.paint_quad(gpui::fill(Bounds::new(o + point(px(x0 as f32), px(0.)), size(px((x1 - x0) as f32), px(RULER - 1.))), gpui::Rgba { a: 0.25, ..rgb(ACCENT) }));
            }
            if y1 > y0 {
                window.paint_quad(gpui::fill(Bounds::new(o + point(px(0.), px(y0 as f32)), size(px(RULER - 1.), px((y1 - y0) as f32))), gpui::Rgba { a: 0.25, ..rgb(ACCENT) }));
            }
        }
        // Horizontal ruler.
        let (start, _) = camera.screen_to_page(r, 0.0);
        let (end, _) = camera.screen_to_page(w, 0.0);
        let mut v = (start / step).floor() * step;
        while v <= end {
            for minor in 1..5 {
                let (sx, _) = camera.page_to_screen(v + step * minor as f64 / 5.0, 0.0);
                if sx > r {
                    window.paint_quad(gpui::fill(Bounds::new(o + point(px(sx as f32), px(RULER - 5.)), size(px(1.), px(4.))), rgb(TEXT_MUTED)));
                }
            }
            let (sx, _) = camera.page_to_screen(v, 0.0);
            if sx > r {
                window.paint_quad(gpui::fill(Bounds::new(o + point(px(sx as f32), px(RULER - 9.)), size(px(1.), px(8.))), rgb(TEXT_MUTED)));
                let line = text(window, label(v), TEXT_MUTED);
                line.paint(o + point(px(sx as f32 + 3.), px(1.)), px(11.), gpui::TextAlign::Left, None, window, cx).ok();
            }
            v += step;
        }
        // Vertical ruler (labels drawn horizontally, small enough to fit).
        let (_, start) = camera.screen_to_page(0.0, r);
        let (_, end) = camera.screen_to_page(0.0, h);
        let mut v = (start / step).floor() * step;
        while v <= end {
            for minor in 1..5 {
                let (_, sy) = camera.page_to_screen(0.0, v + step * minor as f64 / 5.0);
                if sy > r {
                    window.paint_quad(gpui::fill(Bounds::new(o + point(px(RULER - 5.), px(sy as f32)), size(px(4.), px(1.))), rgb(TEXT_MUTED)));
                }
            }
            let (_, sy) = camera.page_to_screen(0.0, v);
            if sy > r {
                window.paint_quad(gpui::fill(Bounds::new(o + point(px(RULER - 9.), px(sy as f32)), size(px(8.), px(1.))), rgb(TEXT_MUTED)));
                // One digit per row keeps long numbers inside the narrow ruler.
                for (i, ch) in label(v).chars().enumerate() {
                    let line = text(window, ch.to_string(), TEXT_MUTED);
                    line.paint(o + point(px(3.), px(sy as f32 + 2. + i as f32 * 9.)), px(9.), gpui::TextAlign::Left, None, window, cx).ok();
                }
            }
            v += step;
        }
        window.paint_quad(gpui::fill(Bounds::new(o, size(px(RULER), px(RULER))), rgb(BG_PANEL)));
    });
}

impl Editor {
    fn page_guides(&self) -> (NodeId, Vec<Guide>) {
        let e = self.engine.borrow();
        let page = e.current_page();
        (page, e.document().get(page).map(|p| p.props.guides.clone()).unwrap_or_default())
    }

    /// Canvas-local pixel position of a window point.
    fn canvas_local(&self, p: Point<Pixels>) -> (f64, f64) {
        let o = self.canvas_bounds.get().origin;
        (f32::from(p.x - o.x) as f64, f32::from(p.y - o.y) as f64)
    }

    /// Which ruler (if shown) is under a window point: the axis of the guide it creates.
    fn ruler_at(&self, p: Point<Pixels>) -> Option<GuideAxis> {
        if !self.show_rulers {
            return None;
        }
        let (x, y) = self.canvas_local(p);
        let r = RULER as f64;
        match (x < r, y < r) {
            (true, true) => None,
            (_, true) => Some(GuideAxis::Y),
            (true, _) => Some(GuideAxis::X),
            _ => None,
        }
    }

    /// Index of the guide under a window point.
    pub(crate) fn guide_at(&self, p: Point<Pixels>) -> Option<(usize, GuideAxis)> {
        let (x, y) = self.canvas_local(p);
        let cam = self.camera.get();
        let (_, guides) = self.page_guides();
        guides
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let (sx, sy) = cam.page_to_screen(g.offset, g.offset);
                (i, g.axis, if g.axis == GuideAxis::X { (sx - x).abs() } else { (sy - y).abs() })
            })
            .filter(|(_, _, d)| *d <= GUIDE_HIT)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(i, a, _)| (i, a))
    }

    pub(crate) fn guide_cursor(&self, p: Point<Pixels>) -> Option<CursorStyle> {
        let axis = self.ruler_at(p).or_else(|| self.guide_at(p).map(|(_, a)| a))?;
        Some(if axis == GuideAxis::X { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown })
    }

    /// Starts dragging a new guide from a ruler or an existing guide. Returns
    /// whether the press was taken.
    pub(crate) fn guide_mouse_down(&mut self, ev: &MouseDownEvent) -> bool {
        let p = self.page_point(ev.position);
        if let Some(axis) = self.ruler_at(ev.position) {
            let offset = if axis == GuideAxis::X { p.x } else { p.y };
            self.drag = Some(Drag::Guide { index: None, guide: Guide { axis, offset: offset.round() } });
            return true;
        }
        if self.tool != crate::tools::Tool::Move {
            return false;
        }
        let Some((index, _)) = self.guide_at(ev.position) else { return false };
        let (_, guides) = self.page_guides();
        self.drag = Some(Drag::Guide { index: Some(index), guide: guides[index] });
        true
    }

    /// Moves the dragged guide (snapped to layers, rounded to whole pixels).
    pub(crate) fn guide_mouse_move(&mut self, index: Option<usize>, mut guide: Guide, pos: Point<Pixels>) {
        let p = self.page_point(pos);
        let page = self.engine.borrow().current_page();
        let targets = self.snap_targets(page, &[]);
        let (q, _) = crate::snap::snap_point(p, &targets, self.snap_tolerance());
        guide.offset = if guide.axis == GuideAxis::X { q.x } else { q.y };
        if (guide.offset - (if guide.axis == GuideAxis::X { p.x } else { p.y })).abs() < 1e-9 {
            guide.offset = guide.offset.round();
        }
        self.drag = Some(Drag::Guide { index, guide });
    }

    /// Drops the dragged guide: on a ruler (or outside the canvas) it is deleted.
    pub(crate) fn guide_mouse_up(&mut self, index: Option<usize>, guide: Guide, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let b = self.canvas_bounds.get();
        let (x, y) = self.canvas_local(pos);
        let outside = x < 0.0 || y < 0.0 || x > f32::from(b.size.width) as f64 || y > f32::from(b.size.height) as f64;
        let on_ruler = self.show_rulers && (if guide.axis == GuideAxis::X { x < RULER as f64 } else { y < RULER as f64 });
        let remove = outside || on_ruler;
        let (page, mut guides) = self.page_guides();
        match (index, remove) {
            (None, true) => return,
            (Some(i), true) if i < guides.len() => {
                guides.remove(i);
            }
            (Some(i), false) if i < guides.len() => guides[i] = guide,
            (None, false) => guides.push(guide),
            _ => return,
        }
        self.run(json!({"command": "update_nodes", "updates": [{"id": page.to_string(), "guides": guides}]}), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_steps_are_round_and_spaced() {
        assert_eq!(tick_step(1.0), 100.0);
        assert_eq!(tick_step(2.0), 50.0);
        assert_eq!(tick_step(0.1), 1000.0);
        assert_eq!(tick_step(16.0), 5.0);
        assert_eq!(tick_step(0.5), 200.0);
    }

    #[test]
    fn guide_targets_only_snap_their_axis() {
        let t = guide_targets(&[Guide { axis: GuideAxis::X, offset: 100.0 }]);
        let (q, _) = crate::snap::snap_point(kurbo::Point::new(103.0, 50.0), &t, 5.0);
        assert_eq!((q.x, q.y), (100.0, 50.0));
        let moving = Rect::new(0.0, 0.0, 98.0, 40.0);
        let (dx, dy, _) = crate::snap::snap_rect(moving, &t, 5.0);
        assert_eq!((dx, dy), (2.0, 0.0));
    }
}
