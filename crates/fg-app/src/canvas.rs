//! Canvas painting: tile-cached document rendering (see docs/phase-0.md)
//! plus overlays (selection, agent activity) drawn with GPUI primitives.

use fg_model::{Document, NodeId};
use fg_render::{Camera, cpu::CpuRenderer};
use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, RenderImage, Rgba, SharedString, Window, point, px, rgb, size,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

const TILE: u32 = 512;
const MAX_TILES: usize = 512;
/// UI-thread rasterization budget per frame, spent on tiles invalidated by
/// edits so changes appear in the same frame. Everything else (pan, zoom)
/// is rasterized by the worker pool.
const SYNC_BUDGET_MS: f64 = 6.0;

type TileKey = (u64, i64, i64);

struct Tile {
    image: Arc<RenderImage>,
    last_used: u64,
    /// Content is outdated (an edit touched it); still drawn until replaced.
    stale: bool,
}

struct Job {
    key: TileKey,
    epoch: u64,
    doc: Document,
    page: NodeId,
    background: fg_model::Color,
}

struct Done {
    key: TileKey,
    epoch: u64,
    image: Arc<RenderImage>,
}

/// Background rasterizers. Each owns a single-threaded renderer; jobs carry
/// an O(1) document snapshot.
struct Workers {
    jobs: std::sync::mpsc::Sender<Job>,
    done: std::sync::mpsc::Receiver<Done>,
    count: usize,
}

impl Workers {
    fn spawn(wake: futures::channel::mpsc::UnboundedSender<()>) -> Self {
        let count = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(2).clamp(1, 6));
        let (job_tx, job_rx) = std::sync::mpsc::channel::<Job>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Done>();
        let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
        for i in 0..count {
            let job_rx = job_rx.clone();
            let done_tx = done_tx.clone();
            let wake = wake.clone();
            std::thread::Builder::new()
                .name(format!("tile-{i}"))
                .spawn(move || {
                    let mut r = CpuRenderer::new(TILE as u16, TILE as u16, 0);
                    loop {
                        let job = { job_rx.lock().ok().and_then(|rx| rx.recv().ok()) };
                        let Some(job) = job else { break };
                        let image = rasterize(&mut r, &job.doc, job.page, job.background, job.key);
                        if done_tx.send(Done { key: job.key, epoch: job.epoch, image }).is_err() {
                            break;
                        }
                        wake.unbounded_send(()).ok();
                    }
                })
                .expect("spawn tile worker");
        }
        Self { jobs: job_tx, done: done_rx, count }
    }
}

fn rasterize(r: &mut CpuRenderer, doc: &Document, page: NodeId, background: fg_model::Color, (lvl, ix, iy): TileKey) -> Arc<RenderImage> {
    let level = f64::from_bits(lvl);
    let t = TILE as f64;
    let cam = Camera { zoom: level, pan_x: -(ix as f64) * t, pan_y: -(iy as f64) * t };
    r.render(doc, page, &cam, Some(background));
    to_render_image(r)
}

/// Rendered tiles keyed by (zoom level, tile x, tile y) in device pixels.
/// Edits only invalidate tiles overlapping what changed.
pub struct TileCache {
    renderer: Option<CpuRenderer>,
    workers: Option<Workers>,
    wake: futures::channel::mpsc::UnboundedSender<()>,
    tiles: HashMap<TileKey, Tile>,
    /// Tiles being rendered by workers, with the epoch they were requested at.
    pending: HashMap<TileKey, u64>,
    /// Epoch at which each tile was last invalidated; worker results from
    /// before that are discarded.
    invalid_at: HashMap<TileKey, u64>,
    cleared_at: u64,
    epoch: u64,
    page: Option<NodeId>,
    version: u64,
    /// Last known painted bounds of every node on the page.
    bounds: HashMap<NodeId, kurbo::Rect>,
    frame: u64,
}

impl TileCache {
    /// `wake` is signalled whenever a worker finishes a tile.
    pub fn new(wake: futures::channel::mpsc::UnboundedSender<()>) -> Self {
        Self {
            renderer: None,
            workers: None,
            wake,
            tiles: HashMap::new(),
            pending: HashMap::new(),
            invalid_at: HashMap::new(),
            cleared_at: 0,
            epoch: 0,
            page: None,
            version: 0,
            bounds: HashMap::new(),
            frame: 0,
        }
    }

    /// The document was replaced: drop every tile at the next paint.
    pub fn forget_document(&mut self) {
        self.page = None;
    }

    fn clear(&mut self, window: &mut Window) {
        for (_, tile) in self.tiles.drain() {
            window.drop_image(tile.image).ok();
        }
        self.invalid_at.clear();
        self.cleared_at = self.epoch;
    }

    fn snapshot(&mut self, doc: &Document, page: NodeId) {
        self.bounds = doc
            .descendants(page)
            .into_iter()
            .filter_map(|id| fg_render::visual_bounds(doc, id).map(|b| (id, b)))
            .collect();
    }

    /// Brings the cache up to date with `doc`, invalidating affected tiles.
    fn sync(&mut self, doc: &Document, page: NodeId, window: &mut Window) {
        if self.page == Some(page) && self.version == doc.version() {
            return;
        }
        self.epoch += 1;
        let same_page = self.page == Some(page);
        let changed = same_page.then(|| doc.changed_since(self.version)).flatten();
        self.page = Some(page);
        self.version = doc.version();
        let changed = match changed {
            // Page-level changes (background) repaint everything.
            Some(c) if !c.contains(&page) => c,
            _ => {
                if same_page {
                    // Keep showing old tiles while new ones render.
                    for (k, t) in self.tiles.iter_mut() {
                        t.stale = true;
                        self.invalid_at.insert(*k, self.epoch);
                    }
                } else {
                    self.clear(window);
                }
                self.snapshot(doc, page);
                return;
            }
        };
        // Changed nodes plus everything inside them (moving a frame moves its children).
        let mut affected = std::collections::HashSet::new();
        for id in changed {
            affected.insert(id);
            if doc.get(id).is_some() {
                affected.extend(doc.descendants(id));
            }
        }
        let mut dirty: Vec<kurbo::Rect> = vec![];
        for id in affected {
            if let Some(old) = self.bounds.remove(&id) {
                dirty.push(old);
            }
            if doc.page_of(id) == Some(page)
                && let Some(new) = fg_render::visual_bounds(doc, id)
            {
                dirty.push(new);
                self.bounds.insert(id, new);
            }
        }
        let t = TILE as f64;
        for (k, tile) in self.tiles.iter_mut() {
            let l = f64::from_bits(k.0);
            let r = kurbo::Rect::new(k.1 as f64 * t / l, k.2 as f64 * t / l, (k.1 + 1) as f64 * t / l, (k.2 + 1) as f64 * t / l);
            if dirty.iter().any(|d| d.intersect(r).area() > 0.0 || (d.width() == 0.0 || d.height() == 0.0) && r.contains(d.origin())) {
                tile.stale = true;
                self.invalid_at.insert(*k, self.epoch);
            }
        }
    }

    fn valid(&self, key: &TileKey, epoch: u64) -> bool {
        epoch >= self.cleared_at && self.invalid_at.get(key).is_none_or(|i| epoch >= *i)
    }

    fn insert(&mut self, key: TileKey, image: Arc<RenderImage>, window: &mut Window) {
        let tile = Tile { image, last_used: self.frame, stale: false };
        if let Some(old) = self.tiles.insert(key, tile) {
            window.drop_image(old.image).ok();
        }
        self.invalid_at.remove(&key);
    }

    /// Takes finished worker tiles. Returns true if any arrived.
    fn receive(&mut self, window: &mut Window) -> bool {
        let Some(w) = &self.workers else { return false };
        let done: Vec<Done> = w.done.try_iter().collect();
        let any = !done.is_empty();
        for d in done {
            if self.pending.get(&d.key) == Some(&d.epoch) {
                self.pending.remove(&d.key);
            }
            if self.valid(&d.key, d.epoch) {
                self.insert(d.key, d.image, window);
            } else {
                window.drop_image(d.image).ok();
            }
        }
        any
    }
}

/// Zoom levels are quantized to half-octaves; tiles render at the level at or
/// above the current zoom and are scaled down, so they stay crisp.
fn zoom_level(zoom: f64) -> f64 {
    2f64.powf((zoom.log2() * 2.0).ceil() / 2.0)
}

/// Converts Vello's premultiplied RGBA into the BGRA image GPUI expects.
pub fn to_render_image(r: &CpuRenderer) -> Arc<RenderImage> {
    let mut buf = r.pixels().to_vec();
    for p in buf.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let (w, h) = r.size();
    let img = image::RgbaImage::from_raw(w as u32, h as u32, buf).expect("buffer size matches");
    Arc::new(RenderImage::new([image::Frame::new(img)]))
}

pub fn to_rgba(c: fg_model::Color) -> Rgba {
    Rgba { r: c.r, g: c.g, b: c.b, a: c.a }
}

/// Paints `page` of `doc` into `bounds`. Returns true while tiles are still
/// being rendered (the caller should schedule another frame).
pub fn paint_document(
    cache: &mut TileCache,
    doc: &Document,
    page: NodeId,
    background: fg_model::Color,
    camera: &Camera,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> bool {
    let t_start = Instant::now();
    let scale = window.scale_factor() as f64;
    cache.sync(doc, page, window);
    cache.receive(window);
    cache.frame += 1;
    let zoom = camera.zoom * scale;
    let level = zoom_level(zoom);
    let pan_x = (camera.pan_x * scale).round();
    let pan_y = (camera.pan_y * scale).round();
    let dev_w = f32::from(bounds.size.width) as f64 * scale;
    let dev_h = f32::from(bounds.size.height) as f64 * scale;
    let t = TILE as f64;

    let tile_rect = |lvl: f64, ix: i64, iy: i64| {
        let k = zoom / lvl;
        let x = ix as f64 * t * k + pan_x;
        let y = iy as f64 * t * k + pan_y;
        Bounds::new(
            point(bounds.origin.x + px((x / scale) as f32), bounds.origin.y + px((y / scale) as f32)),
            size(px((t * k / scale) as f32), px((t * k / scale) as f32)),
        )
    };
    let tile_range = |lvl: f64, x0: f64, y0: f64, x1: f64, y1: f64| {
        let k = t * zoom / lvl;
        (
            ((x0 - pan_x) / k).floor() as i64,
            ((y0 - pan_y) / k).floor() as i64,
            ((x1 - pan_x) / k).ceil() as i64 - 1,
            ((y1 - pan_y) / k).ceil() as i64 - 1,
        )
    };

    // Visible tiles, closest to the viewport center first.
    let (x0, y0, x1, y1) = tile_range(level, 0.0, 0.0, dev_w, dev_h);
    let (cx, cy) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
    let mut visible: Vec<TileKey> = (y0..=y1).flat_map(|iy| (x0..=x1).map(move |ix| (level.to_bits(), ix, iy))).collect();
    visible.sort_by(|a, b| {
        let da = (a.1 as f64 - cx).powi(2) + (a.2 as f64 - cy).powi(2);
        let db = (b.1 as f64 - cx).powi(2) + (b.2 as f64 - cy).powi(2);
        da.total_cmp(&db)
    });

    // 1. Stale tiles (edits): re-render on this thread within budget.
    for key in &visible {
        if t_start.elapsed().as_secs_f64() * 1000.0 >= SYNC_BUDGET_MS {
            break;
        }
        if cache.tiles.get(key).is_some_and(|t| t.stale) {
            let r = cache.renderer.get_or_insert_with(|| CpuRenderer::new(TILE as u16, TILE as u16, 0));
            let image = rasterize(r, doc, page, background, *key);
            cache.insert(*key, image, window);
        }
    }

    // 2. Everything else that's missing or stale goes to the workers.
    let workers = match cache.workers.take() {
        Some(w) => w,
        None => Workers::spawn(cache.wake.clone()),
    };
    let max_in_flight = workers.count * 2;
    for key in &visible {
        let needs = cache.tiles.get(key).is_none_or(|t| t.stale);
        if !needs || cache.pending.len() >= max_in_flight {
            continue;
        }
        if cache.pending.get(key).is_some_and(|e| cache.valid(key, *e)) {
            continue; // already requested with current content
        }
        let job = Job { key: *key, epoch: cache.epoch, doc: doc.clone(), page, background };
        if workers.jobs.send(job).is_ok() {
            cache.pending.insert(*key, cache.epoch);
        }
    }
    cache.workers = Some(workers);

    // 3. Paint: available tiles; holes filled from other zoom levels.
    window.paint_quad(gpui::fill(bounds, to_rgba(background)));
    let mut busy = false;
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let mut levels: Vec<u64> = cache.tiles.keys().map(|k| k.0).filter(|l| *l != level.to_bits()).collect();
        levels.sort_unstable();
        levels.dedup();
        // Farthest first, closest last so the best data ends on top.
        levels.sort_by(|a, b| {
            let da = (f64::from_bits(*a).log2() - level.log2()).abs();
            let db = (f64::from_bits(*b).log2() - level.log2()).abs();
            db.total_cmp(&da)
        });
        for key in &visible {
            let frame = cache.frame;
            if let Some(tile) = cache.tiles.get_mut(key) {
                tile.last_used = frame;
                busy |= tile.stale;
                let tb = tile_rect(level, key.1, key.2);
                window.paint_image(tb, tb, Default::default(), tile.image.clone(), 0, false).ok();
                continue;
            }
            busy = true;
            let clip = tile_rect(level, key.1, key.2);
            let o = (f32::from(clip.origin.x - bounds.origin.x) as f64 * scale, f32::from(clip.origin.y - bounds.origin.y) as f64 * scale);
            let sz = f32::from(clip.size.width) as f64 * scale;
            window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                for &lb in &levels {
                    let lvl = f64::from_bits(lb);
                    let (a0, b0, a1, b1) = tile_range(lvl, o.0, o.1, o.0 + sz, o.1 + sz);
                    for jy in b0..=b1 {
                        for jx in a0..=a1 {
                            if let Some(tile) = cache.tiles.get(&(lb, jx, jy)) {
                                let tb = tile_rect(lvl, jx, jy);
                                window.paint_image(tb, tb, Default::default(), tile.image.clone(), 0, false).ok();
                            }
                        }
                    }
                }
            });
        }
    });

    if cache.tiles.len() > MAX_TILES {
        let mut by_age: Vec<_> = cache.tiles.iter().map(|(k, v)| (v.last_used, *k)).collect();
        by_age.sort_unstable();
        for (_, k) in by_age.into_iter().take(cache.tiles.len() - MAX_TILES * 3 / 4) {
            if let Some(tile) = cache.tiles.remove(&k) {
                window.drop_image(tile.image).ok();
            }
            cache.invalid_at.remove(&k);
        }
    }
    busy || !cache.pending.is_empty()
}

/// Outline drawn over the canvas, in page coordinates.
pub struct Overlay {
    /// Corners of the (possibly rotated) node outline, in page coordinates.
    pub corners: [kurbo::Point; 4],
    pub color: u32,
    pub width: f32,
    pub label: Option<SharedString>,
    pub dashed: bool,
}

pub fn paint_overlays(overlays: &[Overlay], camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let to_screen = |p: kurbo::Point| {
        let (x, y) = camera.page_to_screen(p.x, p.y);
        point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32))
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for o in overlays {
            let pts = o.corners.map(to_screen);
            let mut pb = PathBuilder::stroke(px(o.width));
            if o.dashed {
                pb = pb.dash_array(&[px(4.), px(3.)]);
            }
            pb.move_to(pts[0]);
            for p in &pts[1..] {
                pb.line_to(*p);
            }
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(o.color));
            }
            if let Some(label) = &o.label {
                // Small tag above the top-left corner.
                
                let run = gpui::TextRun {
                    len: label.len(),
                    font: gpui::font(crate::theme::FONT),
                    color: Hsla::white(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(label.clone(), px(11.), &[run], None);
                let tag = Bounds::new(point(pts[0].x, pts[0].y - px(20.)), size(line.width + px(12.), px(18.)));
                window.paint_quad(gpui::fill(tag, rgb(o.color)).corner_radii(px(3.)));
                line.paint(point(tag.origin.x + px(6.), tag.origin.y + px(2.)), px(14.), gpui::TextAlign::Left, None, window, cx).ok();
            }
        }
    });
}

/// Resize handles, marquee rectangle and the selection size label.
pub fn paint_handles(
    handles: &[kurbo::Point],
    marquee: Option<kurbo::Rect>,
    size_label: Option<&(kurbo::Point, String)>,
    camera: &Camera,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let to_screen = |p: kurbo::Point| {
        let (x, y) = camera.page_to_screen(p.x, p.y);
        point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32))
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        if let Some(r) = marquee {
            let a = to_screen(kurbo::Point::new(r.x0, r.y0));
            let b = to_screen(kurbo::Point::new(r.x1, r.y1));
            window.paint_quad(
                gpui::fill(Bounds::from_corners(a, b), gpui::rgba(0x0d99ff14))
                    .border_widths(px(1.))
                    .border_color(rgb(crate::theme::ACCENT)),
            );
        }
        for h in handles {
            let c = to_screen(*h);
            let r = Bounds::new(point(c.x - px(4.), c.y - px(4.)), size(px(8.), px(8.)));
            window.paint_quad(gpui::fill(r, rgb(0xffffff)).border_widths(px(1.)).border_color(rgb(crate::theme::ACCENT)));
        }
        if let Some((anchor, text)) = size_label {
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::font(crate::theme::FONT),
                color: Hsla::white(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(SharedString::from(text.clone()), px(11.), &[run], None);
            let c = to_screen(*anchor);
            let w = line.width + px(10.);
            let pill = Bounds::new(point(c.x - w / 2., c.y + px(8.)), size(w, px(18.)));
            window.paint_quad(gpui::fill(pill, rgb(crate::theme::ACCENT)).corner_radii(px(3.)));
            line.paint(point(pill.origin.x + px(5.), pill.origin.y + px(2.)), px(14.), gpui::TextAlign::Left, None, window, cx).ok();
        }
    });
}

/// Smart guides (Figma uses red for these).
pub fn paint_guides(guides: &[crate::snap::Guide], camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window) {
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for g in guides {
            let (a, b) = if g.vertical {
                (camera.page_to_screen(g.pos, g.from), camera.page_to_screen(g.pos, g.to))
            } else {
                (camera.page_to_screen(g.from, g.pos), camera.page_to_screen(g.to, g.pos))
            };
            let (ax, ay) = (bounds.origin.x + px(a.0 as f32), bounds.origin.y + px(a.1 as f32));
            let (bx, by) = (bounds.origin.x + px(b.0 as f32), bounds.origin.y + px(b.1 as f32));
            let r = if g.vertical {
                Bounds::new(point(ax - px(0.5), ay), size(px(1.), by - ay))
            } else {
                Bounds::new(point(ax, ay - px(0.5)), size(bx - ax, px(1.)))
            };
            window.paint_quad(gpui::fill(r, rgb(0xf24822)));
        }
    });
}

/// Names above top-level frames, like Figma.
pub fn paint_frame_labels(labels: &[(kurbo::Point, String, u32)], camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for (anchor, text, color) in labels {
            let (x, y) = camera.page_to_screen(anchor.x, anchor.y);
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::font(crate::theme::FONT),
                color: rgb(*color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(SharedString::from(text.clone()), px(11.), &[run], None);
            let origin = point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32 - 18.0));
            line.paint(origin, px(14.), gpui::TextAlign::Left, None, window, cx).ok();
        }
    });
}

/// Pen tool preview: the path so far (page coordinates), its anchors and the
/// handle lines of smooth points.
/// Path being drawn or edited: the path, its anchors (`true` = highlighted)
/// and handle lines (anchor → handle).
pub fn paint_pen(path: &kurbo::BezPath, anchors: &[(kurbo::Point, bool)], handles: &[(kurbo::Point, kurbo::Point)], camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window) {
    let to_screen = |p: kurbo::Point| {
        let (x, y) = camera.page_to_screen(p.x, p.y);
        point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32))
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let mut pb = PathBuilder::stroke(px(1.5));
        let mut any = false;
        for el in path.elements() {
            match *el {
                kurbo::PathEl::MoveTo(p) => pb.move_to(to_screen(p)),
                kurbo::PathEl::LineTo(p) => {
                    pb.line_to(to_screen(p));
                    any = true;
                }
                kurbo::PathEl::QuadTo(a, p) => {
                    pb.curve_to(to_screen(p), to_screen(a));
                    any = true;
                }
                kurbo::PathEl::CurveTo(a, b, p) => {
                    pb.cubic_bezier_to(to_screen(p), to_screen(a), to_screen(b));
                    any = true;
                }
                kurbo::PathEl::ClosePath => pb.close(),
            }
        }
        if any && let Ok(p) = pb.build() {
            window.paint_path(p, rgb(crate::theme::ACCENT));
        }
        for (a, b) in handles {
            let mut pb = PathBuilder::stroke(px(1.));
            pb.move_to(to_screen(*a));
            pb.line_to(to_screen(*b));
            if let Ok(p) = pb.build() {
                window.paint_path(p, rgb(crate::theme::ACCENT));
            }
            let c = to_screen(*b);
            window.paint_quad(gpui::fill(Bounds::new(point(c.x - px(2.5), c.y - px(2.5)), size(px(5.), px(5.))), rgb(crate::theme::ACCENT)).corner_radii(px(2.5)));
        }
        for (a, highlighted) in anchors {
            let c = to_screen(*a);
            let fill = if *highlighted { rgb(crate::theme::ACCENT) } else { rgb(0xffffff) };
            window.paint_quad(
                gpui::fill(Bounds::new(point(c.x - px(3.5), c.y - px(3.5)), size(px(7.), px(7.))), fill)
                    .border_widths(px(1.))
                    .border_color(rgb(crate::theme::ACCENT))
                    .corner_radii(px(3.5)),
            );
        }
    });
}

/// Gradient handles or image crop frame (see `paint_edit.rs`), in page coordinates.
pub fn paint_paint_edit(o: &crate::paint_edit::PaintOverlay, camera: &Camera, bounds: Bounds<Pixels>, window: &mut Window) {
    use crate::paint_edit::MarkerShape;
    let to_screen = |p: kurbo::Point| {
        let (x, y) = camera.page_to_screen(p.x, p.y);
        point(bounds.origin.x + px(x as f32), bounds.origin.y + px(y as f32))
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let stroke = |window: &mut Window, pts: &[kurbo::Point], close: bool, width: f32, color: u32| {
            let mut pb = PathBuilder::stroke(px(width));
            for (i, p) in pts.iter().enumerate() {
                if i == 0 {
                    pb.move_to(to_screen(*p));
                } else {
                    pb.line_to(to_screen(*p));
                }
            }
            if close {
                pb.close();
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(color));
            }
        };
        if o.outline.len() > 2 {
            stroke(window, &o.outline, true, 1.5, crate::theme::ACCENT);
        }
        for (a, b) in &o.lines {
            // A white halo under the line keeps it visible on any fill.
            stroke(window, &[*a, *b], false, 3.0, 0xffffff);
            stroke(window, &[*a, *b], false, 1.0, 0x1e1e1e);
        }
        for m in &o.markers {
            let c = to_screen(m.p);
            let ring = if m.selected { crate::theme::ACCENT } else { 0x1e1e1e };
            match m.shape {
                MarkerShape::Dot => {
                    let r = Bounds::new(point(c.x - px(5.), c.y - px(5.)), size(px(10.), px(10.)));
                    window.paint_quad(gpui::fill(r, rgb(0xffffff)).border_widths(px(1.5)).border_color(rgb(ring)).corner_radii(px(5.)));
                }
                MarkerShape::Square => {
                    let r = Bounds::new(point(c.x - px(4.), c.y - px(4.)), size(px(8.), px(8.)));
                    window.paint_quad(gpui::fill(r, rgb(0xffffff)).border_widths(px(1.)).border_color(rgb(crate::theme::ACCENT)));
                }
                MarkerShape::Swatch(color) => {
                    let outer = Bounds::new(point(c.x - px(7.), c.y - px(7.)), size(px(14.), px(14.)));
                    window.paint_quad(gpui::fill(outer, rgb(0xffffff)).border_widths(px(if m.selected { 2. } else { 1. })).border_color(rgb(ring)).corner_radii(px(3.)));
                    let inner = Bounds::new(point(c.x - px(5.), c.y - px(5.)), size(px(10.), px(10.)));
                    window.paint_quad(gpui::fill(inner, rgb(color)).corner_radii(px(2.)));
                }
            }
        }
    });
}
