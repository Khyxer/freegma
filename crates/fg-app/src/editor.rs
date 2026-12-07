//! The editor window: state, canvas input and the canvas element.
//! Panels (layers, properties, toolbar) live in `panels.rs`.

use crate::canvas::{self, Overlay, TileCache};
use crate::text_edit::{self, TextEdit, TextEditEvent};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::*;
use crate::tools::{Handle, Tool};
use crate::vector_edit::{self as vedit, Part, PointRef, VectorEdit};
use fg_api::live::LiveRequest;
use fg_api::{Command, Engine, Response};
use fg_model::{Document, NodeId, NodeKind};
use fg_render::Camera;
use gpui::{
    Bounds, Context, CursorStyle, ElementInputHandler, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent, SharedString, Subscription, Window, canvas, div,
    prelude::*, px, rgb,
};
use kurbo::{Affine, Point as KPoint, Rect, Vec2};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const USER: &str = "user";
/// How long the canvas highlights layers an agent just changed.
const AGENT_HIGHLIGHT: Duration = Duration::from_millis(2500);
/// Handle hit radius in screen pixels.
const HANDLE_HIT: f64 = 6.0;

pub(crate) enum Drag {
    Pan { last: Point<Pixels> },
    Move { start: KPoint, origins: Vec<(NodeId, f64, f64)>, gesture: String, start_bounds: Option<Rect>, targets: Vec<Rect> },
    Create { id: NodeId, start: KPoint, gesture: String, targets: Vec<Rect> },
    Resize { id: NodeId, handle: Handle, start: fg_model::Props, parent_t: Affine, gesture: String, targets: Vec<Rect> },
    /// Resizing a multi-selection: everything scales inside the union box.
    ResizeMany { handle: Handle, union: Rect, starts: Vec<(NodeId, Rect, Affine)>, gesture: String, targets: Vec<Rect> },
    Marquee { start: KPoint, current: KPoint },
    /// Dragging children of an auto layout frame: reorder instead of moving.
    Reorder { parent: NodeId, ids: Vec<NodeId>, index: Option<usize>, gesture: String },
    Text,
    /// Dragging a ruler guide: `index` is None for a new one.
    Guide { index: Option<usize>, guide: fg_model::Guide },
    /// Dragging a vector anchor or handle; `paths` are the page-space paths at the start.
    /// `sel` are the anchors an anchor drag moves; `collapse` selects only `target` if the
    /// press turns out to be a click; `targets` are the snap targets.
    VectorPoint {
        id: NodeId,
        target: PointRef,
        part: Part,
        sel: Vec<PointRef>,
        start: KPoint,
        paths: vedit::Paths,
        rules: Vec<fg_model::WindingRule>,
        gesture: String,
        moved: bool,
        collapse: bool,
        targets: Vec<Rect>,
    },
    /// Marquee over a vector's anchors; `base` stays selected (Shift); a click without
    /// moving exits point editing when `click_exits`.
    VectorMarquee { id: NodeId, start: KPoint, current: KPoint, base: Vec<PointRef>, paths: vedit::Paths, click_exits: bool },
    /// Ctrl+drag on a segment: bends it through the pointer.
    VectorBend { id: NodeId, seg: PointRef, t: f64, paths: vedit::Paths, rules: Vec<fg_model::WindingRule>, gesture: String },
    /// Dragging a gradient handle/stop or the image crop (see `paint_edit_ui.rs`).
    Paint(crate::paint_edit_ui::PaintDrag),
}

/// What an editor asks of the workspace (tabs, files).
pub enum EditorEvent {
    /// Open a file (an existing tab for it is reused unless `new_tab`).
    Open { path: PathBuf, new_tab: bool },
    /// Ctrl+N: a new file in Drafts, in a new tab.
    NewFile,
    /// Ctrl+O.
    OpenDialog,
    /// Ctrl+W, after unsaved changes were dealt with.
    CloseTab,
    /// Ctrl+Tab / Ctrl+Shift+Tab.
    SwitchTab(isize),
    GoHome,
    /// Ctrl+Shift+N.
    NewWindow,
    /// The document was written to `path` (for thumbnails and the file browser).
    Saved { path: PathBuf, doc: Document },
}

impl gpui::EventEmitter<EditorEvent> for Editor {}

pub struct Editor {
    pub(crate) focus: FocusHandle,
    pub(crate) engine: Rc<RefCell<Engine>>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) saved_version: u64,
    pub(crate) camera: Rc<Cell<Camera>>,
    pub(crate) canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) tiles: Rc<RefCell<TileCache>>,
    pub(crate) tool: Tool,
    pub(crate) drag: Option<Drag>,
    gesture_seq: u64,
    space_down: bool,
    /// Absolute scale of the touchpad pinch in progress.
    pinch_scale: f64,
    pub(crate) needs_fit: bool,
    cursor: CursorStyle,
    pub(crate) text_edit: Option<(Entity<TextEdit>, Subscription)>,
    pub(crate) fields: HashMap<String, Entity<TextField>>,
    field_subs: Vec<Subscription>,
    /// When each agent activity was first shown.
    activity_seen: HashMap<u64, Instant>,
    pub(crate) status: Option<(String, Instant)>,
    /// Agents seen on the live socket: name → (last request, last change).
    pub(crate) agents: HashMap<String, (Instant, Option<Instant>)>,
    /// Smart guides shown while dragging.
    guides: Vec<crate::snap::Guide>,
    /// Earliest pending timed re-render (highlight expiry, presence…).
    next_wake: Option<Instant>,
    /// Whether the current page had no layers at the last render (first
    /// content, e.g. from an agent, gets framed automatically).
    page_was_empty: bool,
    /// Left panel tab and assets state.
    pub(crate) assets_tab_open: bool,
    /// Path being drawn with the pen tool.
    pub(crate) pen: Option<crate::pen::Pen>,
    /// Vector whose points are being edited.
    pub(crate) vector_edit: Option<VectorEdit>,
    /// Gradient or image crop being edited on the canvas.
    pub(crate) paint_edit: Option<crate::paint_edit_ui::PaintEdit>,
    /// Properties panel: per-corner radius fields shown.
    pub(crate) corners_expanded: bool,
    /// The variables table is open, showing this collection.
    pub(crate) variables_open: bool,
    /// Text or effect style expanded for editing in the local styles list.
    pub(crate) editing_style: Option<NodeId>,
    /// Layout grids are drawn (Ctrl+Shift+4).
    pub(crate) show_grids: bool,
    /// Rulers along the canvas edges (Shift+R).
    pub(crate) show_rulers: bool,
    /// Property chosen in the Variables section, waiting for a variable.
    pub(crate) binding_field: Option<String>,
    pub(crate) variables_collection: Option<NodeId>,
    /// Open right-click menu.
    pub(crate) context_menu: Option<crate::context_menu::ContextMenu>,
    /// Layer or page being renamed in the left panel.
    pub(crate) renaming: Option<NodeId>,
    /// Where dragged layers would drop in the layers panel.
    pub(crate) layer_drop: Option<(NodeId, crate::layers::DropZone)>,
    /// Document version last copied to the recovery file.
    pub(crate) recovery_version: Option<u64>,
    /// Export settings (scale) and the folder of the last export.
    pub(crate) export_scale: f64,
    pub(crate) export_format: fg_model::ExportFormat,
    /// "Code" section of the properties panel: open, and showing Tailwind instead of CSS.
    pub(crate) code_open: bool,
    pub(crate) code_tailwind: bool,
    pub(crate) export_dir: Option<PathBuf>,
    /// Open dropdown menu (by key), and the last one closed by clicking outside it.
    pub(crate) open_menu: Option<String>,
    pub(crate) menu_closed: Option<(String, Instant)>,
    pub(crate) asset_query: String,
    /// Search text of the font family picker.
    pub(crate) font_query: String,
    /// Focus the font search box once it exists.
    pub(crate) focus_font_search: bool,
    pub(crate) asset_thumbs: HashMap<NodeId, (std::sync::Arc<gpui::RenderImage>, u64)>,
    /// Layers panel: collapsed containers and cached flattened rows.
    pub(crate) collapsed: std::collections::HashSet<NodeId>,
    pub(crate) collapse_gen: u64,
    pub(crate) layer_rows: Rc<Vec<(usize, NodeId, bool)>>,
    pub(crate) layer_rows_key: Option<(u64, NodeId, u64)>,
    /// Row last clicked in the layers panel (start of Shift+click ranges).
    pub(crate) layer_anchor: Option<NodeId>,
    pub(crate) layer_scroll: gpui::UniformListScrollHandle,
    /// Selection the layers panel last scrolled to.
    pub(crate) scrolled_to: Vec<NodeId>,
    /// Layers panel autoscroll while dragging near its edges: -1 up, 1 down.
    pub(crate) autoscroll: i8,
    /// Recently opened or saved files, most recent first.
    pub(crate) recent: Vec<PathBuf>,
    /// The file is in the library: it saves itself (like Figma), no Ctrl+S needed.
    pub(crate) autosave: bool,
    /// Version seen at the last autosave tick (saves once edits pause).
    pub(crate) autosave_seen: u64,
}

/// An agent counts as "working" this long after its last change.
pub(crate) const AGENT_ACTIVE: Duration = Duration::from_secs(3);
/// Agents disappear from the presence bar after this long without requests.
pub(crate) const AGENT_SEEN: Duration = Duration::from_secs(300);

impl Editor {
    pub fn new(path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut status = None;
        let doc = match &path {
            Some(p) if p.exists() => {
                match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| Document::from_bytes(&b, 1).map_err(|e| e.to_string())) {
                    Ok(d) => d,
                    Err(e) => {
                        status = Some((format!("Couldn't open {}: {e}", p.display()), Instant::now()));
                        Document::new(1)
                    }
                }
            }
            _ => Document::new(1),
        };
        // Background work (tile workers) wakes the UI through this channel.
        let (wake_tx, mut wake_rx) = futures::channel::mpsc::unbounded::<()>();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while wake_rx.next().await.is_some() {
                while wake_rx.try_recv().is_ok() {}
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut me = Self {
            focus: cx.focus_handle(),
            saved_version: doc.version(),
            engine: Rc::new(RefCell::new(Engine::new(doc))),
            path,
            camera: Rc::new(Cell::new(Camera::default())),
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            tiles: Rc::new(RefCell::new(TileCache::new(wake_tx))),
            tool: Tool::Move,
            drag: None,
            gesture_seq: 0,
            space_down: false,
            pinch_scale: 1.0,
            needs_fit: true,
            cursor: CursorStyle::Arrow,
            text_edit: None,
            fields: HashMap::new(),
            field_subs: vec![],
            activity_seen: HashMap::new(),
            status,
            agents: HashMap::new(),
            guides: vec![],
            next_wake: None,
            page_was_empty: false,
            // FG_LEFT_TAB=assets opens the assets tab at startup (handy for demos/tests).
            assets_tab_open: std::env::var("FG_LEFT_TAB").is_ok_and(|v| v == "assets"),
            pen: None,
            vector_edit: None,
            paint_edit: None,
            renaming: None,
            context_menu: None,
            corners_expanded: false,
            variables_open: false,
            editing_style: None,
            show_grids: true,
            show_rulers: std::env::var("FG_RULERS").is_ok_and(|v| v == "1"),
            binding_field: None,
            variables_collection: None,
            layer_drop: None,
            recovery_version: None,
            export_scale: 1.0,
            export_format: fg_model::ExportFormat::Png,
            code_open: false,
            code_tailwind: false,
            export_dir: None,
            open_menu: None,
            menu_closed: None,
            asset_query: String::new(),
            font_query: String::new(),
            focus_font_search: false,
            asset_thumbs: HashMap::new(),
            collapsed: Default::default(),
            collapse_gen: 0,
            layer_rows: Rc::new(vec![]),
            layer_rows_key: None,
            layer_anchor: None,
            layer_scroll: gpui::UniformListScrollHandle::new(),
            scrolled_to: vec![],
            autoscroll: 0,
            recent: crate::recent::load_recent(),
            autosave: false,
            autosave_seen: 0,
        };
        me.start_autosave_timer(cx);
        me
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Entry point for the live socket.
    pub fn execute_remote(&mut self, req: LiveRequest, cx: &mut Context<Self>) -> Result<Response, String> {
        // Only the app knows the file the document belongs to.
        if let Command::Save(p) = req.command {
            let r = self.save_for_agent(p.path, cx);
            cx.notify();
            return r;
        }
        let before = self.engine.borrow().document().version();
        let r = self.engine.borrow_mut().execute(req.command, &req.author).map_err(|e| e.to_string());
        let changed = self.engine.borrow().document().version() != before;
        let name = req.author.trim_start_matches("agent:").to_string();
        let now = Instant::now();
        let entry = self.agents.entry(name).or_insert((now, None));
        entry.0 = now;
        if changed {
            entry.1 = Some(now);
        }
        cx.notify();
        r
    }

    /// Centers the view on the layers an agent changed most recently.
    pub(crate) fn follow_agent(&mut self, name: &str) {
        let b = self.canvas_bounds.get();
        let (w, h) = (f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
        let engine = self.engine.borrow();
        let doc = engine.document();
        let author = format!("agent:{name}");
        let Some(a) = engine.activity().rev().find(|a| a.author == author || a.author == name) else { return };
        let Some(page) = a.nodes.iter().find_map(|id| doc.page_of(*id)) else { return };
        let bounds = a.nodes.iter().filter(|id| doc.page_of(**id) == Some(page)).filter_map(|id| doc.page_bounds(*id)).reduce(|x, y| x.union(y));
        drop(engine);
        self.engine.borrow_mut().set_page(page);
        if let Some(bounds) = bounds {
            self.camera.set(Camera::fit(bounds, w, h, 96.0, 1.0));
        }
    }

    pub(crate) fn run(&mut self, cmd: Value, cx: &mut Context<Self>) -> Option<Value> {
        self.run_merged(cmd, None, cx)
    }

    pub(crate) fn run_merged(&mut self, cmd: Value, merge: Option<&str>, cx: &mut Context<Self>) -> Option<Value> {
        let cmd: Command = match serde_json::from_value(cmd) {
            Ok(c) => c,
            Err(e) => {
                self.set_status(format!("Internal error: {e}"));
                return None;
            }
        };
        let result = self.engine.borrow_mut().execute_merged(cmd, USER, merge);
        cx.notify();
        match result {
            Ok(r) => r.json().cloned(),
            Err(e) => {
                self.set_status(e.to_string());
                None
            }
        }
    }

    pub(crate) fn set_status(&mut self, msg: String) {
        self.status = Some((msg, Instant::now()));
    }

    pub(crate) fn next_gesture(&mut self, kind: &str) -> String {
        self.gesture_seq += 1;
        format!("{kind}-{}", self.gesture_seq)
    }

    /// Frames the selection, or the page content when nothing is selected.
    pub(crate) fn fit(&mut self) {
        self.fit_to(true);
    }

    /// Frames all the page content (Shift+1).
    pub(crate) fn fit_page(&mut self) {
        self.fit_to(false);
    }

    fn fit_to(&mut self, selection_first: bool) {
        let b = self.canvas_bounds.get();
        let (w, h) = (f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
        if w <= 0.0 {
            return;
        }
        let engine = self.engine.borrow();
        let doc = engine.document();
        let sel_bounds = if selection_first { engine.selection().iter().filter_map(|id| doc.page_bounds(*id)).reduce(|a, b| a.union(b)) } else { None };
        let bounds = sel_bounds.or_else(|| fg_render::page_content_bounds(doc, engine.current_page()));
        self.camera.set(match bounds {
            Some(b) => Camera::fit(b, w, h, 64.0, 1.0),
            None => Camera { pan_x: w / 2.0, pan_y: h / 2.0, zoom: 1.0 },
        });
        self.needs_fit = false;
    }

    /// Window point → canvas-local screen point → page point.
    pub(crate) fn page_point(&self, p: Point<Pixels>) -> KPoint {
        let o = self.canvas_bounds.get().origin;
        let (x, y) = self.camera.get().screen_to_page(f32::from(p.x - o.x) as f64, f32::from(p.y - o.y) as f64);
        KPoint::new(x, y)
    }

    /// Page coordinates → window coordinates.
    fn page_to_window(&self) -> Affine {
        let o = self.canvas_bounds.get().origin;
        let c = self.camera.get();
        Affine::translate((f32::from(o.x) as f64 + c.pan_x, f32::from(o.y) as f64 + c.pan_y)) * Affine::scale(c.zoom)
    }

    // ---- Hit testing ------------------------------------------------------------


    /// Top-most layer under a page point. `deep` returns the innermost layer
    /// instead of the top-level one (Ctrl+click / double-click, like Figma).
    ///
    /// Like Figma, top-level frames (and components/sets) are see-through: a
    /// click inside one picks its direct child; the frame itself is only
    /// picked by its name label, from the layers panel, or when it is empty.
    fn hit_test(&self, p: KPoint, deep: bool) -> Option<NodeId> {
        let engine = self.engine.borrow();
        let doc = engine.document();
        fn hit(doc: &Document, id: NodeId, p: KPoint, deep: bool) -> Option<NodeId> {
            let n = doc.get(id)?;
            if !n.props.visible || n.props.locked {
                return None;
            }
            let local = doc.page_transform(id).inverse() * p;
            let inside = n.local_rect().contains(local);
            let clips = n.kind.is_frame_like() && n.props.clips_content;
            if (deep || n.kind == NodeKind::Group) && (inside || !clips) {
                for (i, c) in n.children.iter().enumerate().rev() {
                    if masked_out(doc, &n.children, i, p) {
                        continue;
                    }
                    if let Some(h) = hit(doc, *c, p, deep) {
                        return Some(if deep { h } else { id });
                    }
                }
            }
            (inside && n.kind != NodeKind::Group).then_some(id)
        }
        let page = doc.node(engine.current_page()).ok()?;
        page.children.iter().rev().find_map(|c| {
            let n = doc.get(*c)?;
            if deep || !see_through(n) {
                return hit(doc, *c, p, deep);
            }
            if !n.props.visible || n.props.locked {
                return None;
            }
            let inside = n.local_rect().contains(doc.page_transform(*c).inverse() * p);
            if !inside && n.props.clips_content {
                return None;
            }
            n.children
                .iter()
                .enumerate()
                .rev()
                .filter(|(i, _)| !masked_out(doc, &n.children, *i, p))
                .find_map(|(_, cc)| hit(doc, *cc, p, false))
                .or_else(|| (inside && n.children.is_empty()).then_some(*c))
        })
    }

    /// Top-level frame whose name label (drawn above it) is under a window point.
    fn frame_label_at(&self, wp: Point<Pixels>) -> Option<NodeId> {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let t = self.page_to_window();
        let (x, y) = (f32::from(wp.x) as f64, f32::from(wp.y) as f64);
        let page = doc.node(engine.current_page()).ok()?;
        page.children.iter().rev().copied().find(|c| {
            let Some(n) = doc.get(*c) else { return false };
            if !n.kind.is_frame_like() || !n.props.visible || n.props.locked {
                return false;
            }
            let a = t * KPoint::new(n.props.x, n.props.y);
            // Approximate label width (11 px Inter), never wider than the frame.
            let frame_w = n.props.width * self.camera.get().zoom;
            let w = (n.props.name.chars().count() as f64 * 6.5 + 16.0).min(frame_w.max(24.0));
            x >= a.x && x <= a.x + w && y >= a.y - 20.0 && y <= a.y
        })
    }

    /// A selected top-level frame containing `p`: clicking its empty area
    /// keeps it selected and drags it (instead of starting a marquee).
    fn selected_frame_at(&self, p: KPoint) -> Option<NodeId> {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let page = engine.current_page();
        engine.selection().iter().copied().find(|id| {
            doc.get(*id).is_some_and(|n| n.parent == Some(page) && see_through(n) && !n.props.locked && n.local_rect().contains(doc.page_transform(*id).inverse() * p))
        })
    }

    pub(crate) fn frame_at_point(&self, p: KPoint) -> NodeId {
        self.frame_at(p)
    }

    /// Deepest frame containing `p` (new shapes go inside it), or the page.
    fn frame_at(&self, p: KPoint) -> NodeId {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let mut parent = engine.current_page();
        'outer: loop {
            let Some(n) = doc.get(parent) else { break };
            for c in n.children.iter().rev() {
                let Some(cn) = doc.get(*c) else { continue };
                if matches!(cn.kind, NodeKind::Frame | NodeKind::Component) && cn.props.visible && cn.local_rect().contains(doc.page_transform(*c).inverse() * p) {
                    parent = *c;
                    continue 'outer;
                }
            }
            break;
        }
        parent
    }

    /// Resize handle of the (single) selected layer under a window point.
    /// Union of the selection's page bounds (for multi-selection handles).
    fn selection_union(&self) -> Option<Rect> {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let page = engine.current_page();
        engine.selection().iter().filter(|id| doc.page_of(**id) == Some(page)).filter_map(|id| doc.page_bounds(*id)).reduce(|a, b| a.union(b))
    }

    fn handle_at_many(&self, p: Point<Pixels>) -> Option<Handle> {
        if self.vector_edit.is_some() || self.paint_edit.is_some() {
            return None;
        }
        if self.engine.borrow().selection().len() < 2 {
            return None;
        }
        let u = self.selection_union()?;
        let t = self.page_to_window();
        let mp = KPoint::new(f32::from(p.x) as f64, f32::from(p.y) as f64);
        Handle::ALL.into_iter().find(|hd| {
            let (fx, fy) = hd.pos();
            (t * KPoint::new(u.x0 + fx * u.width(), u.y0 + fy * u.height())).distance(mp) <= HANDLE_HIT
        })
    }

    fn handle_at(&self, p: Point<Pixels>) -> Option<(NodeId, Handle)> {
        let engine = self.engine.borrow();
        let [id] = engine.selection() else { return None };
        let doc = engine.document();
        let n = doc.get(*id)?;
        if matches!(n.kind, NodeKind::Page | NodeKind::Document) || n.props.locked || self.vector_edit.is_some() || self.paint_edit.is_some() {
            return None;
        }
        let t = self.page_to_window() * doc.page_transform(*id);
        let (w, h) = (n.props.width, n.props.height);
        let mp = KPoint::new(f32::from(p.x) as f64, f32::from(p.y) as f64);
        Handle::ALL.into_iter().find(|hd| {
            let (fx, fy) = hd.pos();
            (t * KPoint::new(fx * w, fy * h)).distance(mp) <= HANDLE_HIT
        }).map(|hd| (*id, hd))
    }

    /// Where dragged layers would land among an auto layout frame's flow,
    /// from the cursor position (page coords).
    fn flow_index(&self, parent: NodeId, moving: &[NodeId], p: KPoint) -> usize {
        let e = self.engine.borrow();
        let doc = e.document();
        let horizontal = doc.get(parent).is_some_and(|n| n.props.layout_mode == fg_model::LayoutMode::Horizontal);
        flow_siblings(doc, parent, moving)
            .iter()
            .filter_map(|id| doc.page_bounds(*id))
            .filter(|b| if horizontal { b.center().x < p.x } else { b.center().y < p.y })
            .count()
    }

    /// Rectangles (page coords) to snap to: visible siblings under `parent`
    /// except `exclude`, plus the parent frame itself.
    pub(crate) fn snap_targets(&self, parent: NodeId, exclude: &[NodeId]) -> Vec<Rect> {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let b = self.canvas_bounds.get();
        let cam = self.camera.get();
        let (x0, y0) = cam.screen_to_page(0.0, 0.0);
        let (x1, y1) = cam.screen_to_page(f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
        let view = Rect::new(x0, y0, x1, y1);
        let mut out: Vec<Rect> = doc
            .get(parent)
            .map(|p| p.children.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !exclude.contains(c) && doc.get(*c).is_some_and(|n| n.props.visible))
            .filter_map(|c| doc.page_bounds(c))
            .filter(|r| r.intersect(view).area() > 0.0)
            .collect();
        out.extend(doc.page_bounds(parent));
        if let Some(page) = doc.get(engine.current_page()) {
            out.extend(crate::rulers::guide_targets(&page.props.guides));
        }
        out
    }

    /// Re-renders after `delay` (timed UI changes like highlight expiry).
    pub(crate) fn wake_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let at = Instant::now() + delay;
        if self.next_wake.is_some_and(|w| w <= at && w > Instant::now()) {
            return;
        }
        self.next_wake = Some(at);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.next_wake = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn snap_tolerance(&self) -> f64 {
        5.0 / self.camera.get().zoom
    }

    // ---- Text editing -------------------------------------------------------------

    pub(crate) fn start_text_edit(&mut self, id: NodeId, merge_key: String, select_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_text_edit(window, cx);
        let engine = self.engine.clone();
        let edit = cx.new(|cx| TextEdit::new(engine, id, merge_key, select_all, cx));
        let sub = cx.subscribe_in(&edit, window, |this, _, ev: &TextEditEvent, window, cx| match ev {
            TextEditEvent::Changed => cx.notify(),
            TextEditEvent::Exit => this.stop_text_edit(window, cx),
            TextEditEvent::Toggle(t) => this.toggle_text_style(*t, cx),
        });
        let focus = edit.read(cx).focus.clone();
        self.engine.borrow_mut().select(vec![id]);
        self.text_edit = Some((edit, sub));
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn stop_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((edit, _)) = self.text_edit.take() else { return };
        let (id, key, empty) = {
            let e = edit.read(cx);
            (e.node, e.merge_key.clone(), e.content().is_empty())
        };
        if empty && self.engine.borrow().document().get(id).is_some() {
            // Like Figma: leaving an empty text layer removes it.
            self.run_merged(json!({"command": "delete_nodes", "ids": [id.to_string()]}), Some(&key), cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn text_local(&self, id: NodeId, p: Point<Pixels>) -> KPoint {
        let t = self.page_to_window() * self.engine.borrow().document().page_transform(id);
        t.inverse() * KPoint::new(f32::from(p.x) as f64, f32::from(p.y) as f64)
    }

    // ---- Keyboard -----------------------------------------------------------------

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed into a field or the text editor are theirs.
        if !self.focus.is_focused(window) {
            return;
        }
        let m = ev.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        let key = ev.keystroke.key.as_str();
        let sel: Vec<String> = self.engine.borrow().selection().iter().map(|s| s.to_string()).collect();
        if self.context_menu.is_some() {
            self.context_menu = None;
            cx.notify();
            if key == "escape" {
                return;
            }
        }
        if self.pen.is_some() && matches!(key, "enter" | "escape") {
            self.finish_pen(cx);
            self.set_tool(Tool::Move);
            cx.notify();
            return;
        }
        if self.paint_edit.is_some() && self.paint_key(key, cx) {
            cx.notify();
            return;
        }
        if self.vector_edit.is_some() && self.vector_key(key, m.shift, ctrl, cx) {
            cx.notify();
            return;
        }
        if let Some(a) = crate::actions::Action::from_keys(key, ctrl, m.shift, m.alt) {
            self.perform(a, window, cx);
            return;
        }
        match key {
            "escape" => {
                self.tool = Tool::Move;
                let mut e = self.engine.borrow_mut();
                // Escape walks up to the parent, like Figma.
                let parent = match e.selection() {
                    [id] => e.document().get(*id).and_then(|n| n.parent).filter(|p| e.document().get(*p).is_some_and(|n| !matches!(n.kind, NodeKind::Page))),
                    _ => None,
                };
                e.select(parent.into_iter().collect());
            }
            "tab" if !ctrl => {
                let next = {
                    let e = self.engine.borrow();
                    crate::nav::tab_target(e.document(), e.current_page(), e.selection(), !m.shift)
                };
                if let Some(id) = next {
                    self.engine.borrow_mut().select(vec![id]);
                }
            }
            "\\" if !ctrl => self.select_parent(),
            "enter" if m.shift => self.select_parent(),
            "enter" => {
                let target = {
                    let e = self.engine.borrow();
                    match e.selection() {
                        [id] => e.document().get(*id).map(|n| (n.id, n.kind, n.children.clone())),
                        _ => None,
                    }
                };
                match target {
                    Some((id, NodeKind::Text, _)) => {
                        let key = self.next_gesture("text");
                        self.start_text_edit(id, key, true, window, cx);
                    }
                    Some((id, NodeKind::Vector | NodeKind::Rectangle | NodeKind::Ellipse, _)) => self.enter_vector_edit(id, cx),
                    Some((id, _, children)) if !children.is_empty() => {
                        let kids = crate::nav::children_of(self.engine.borrow().document(), &[id]);
                        self.engine.borrow_mut().select(if kids.is_empty() { children } else { kids });
                    }
                    _ => {}
                }
            }
            "left" | "right" | "up" | "down" if !sel.is_empty() => {
                let step = if m.shift { 10.0 } else { 1.0 };
                let (dx, dy) = match key {
                    "left" => (-step, 0.0),
                    "right" => (step, 0.0),
                    "up" => (0.0, -step),
                    _ => (0.0, step),
                };
                let updates: Vec<_> = {
                    let engine = self.engine.borrow();
                    engine
                        .selection()
                        .iter()
                        .filter_map(|id| engine.document().get(*id))
                        .map(|n| json!({"id": n.id.to_string(), "x": n.props.x + dx, "y": n.props.y + dy}))
                        .collect()
                };
                self.run_merged(json!({"command": "update_nodes", "updates": updates}), Some("nudge"), cx);
            }
            "1" if m.alt => self.assets_tab_open = false,
            "2" if m.alt => self.assets_tab_open = true,
            "space" => {
                self.space_down = true;
                self.cursor = CursorStyle::OpenHand;
            }
            k if !ctrl => match Tool::from_key(k) {
                Some(t) => self.switch_tool(t, cx),
                None => return,
            },
            _ => return,
        }
        cx.notify();
    }

    /// Shift+Enter or `\`: selects the parent of the selection (not the page).
    fn select_parent(&mut self) {
        let parent = {
            let e = self.engine.borrow();
            crate::nav::parent_of(e.document(), e.selection())
        };
        if let Some(p) = parent {
            self.engine.borrow_mut().select(vec![p]);
        }
    }

    /// Ctrl+D: top-level frames are placed to the right (like Figma), other
    /// layers are duplicated in place.
    pub(crate) fn duplicate(&mut self, cx: &mut Context<Self>) {
        let (ids, offset_x) = {
            let e = self.engine.borrow();
            let doc = e.document();
            let ids: Vec<String> = e.selection().iter().map(|s| s.to_string()).collect();
            let top_frames: Vec<f64> = e
                .selection()
                .iter()
                .filter_map(|id| doc.get(*id))
                .filter(|n| n.kind.is_frame_like() && n.parent.and_then(|p| doc.get(p)).is_some_and(|p| p.kind == NodeKind::Page))
                .map(|n| n.props.width)
                .collect();
            let offset = if top_frames.len() == ids.len() { top_frames.into_iter().fold(0.0, f64::max) + 40.0 } else { 0.0 };
            (ids, offset)
        };
        if let Some(r) = self.run(json!({"command": "duplicate_nodes", "ids": ids, "offset_x": offset_x}), cx) {
            let new: Vec<NodeId> = r["duplicated"].as_array().into_iter().flatten().filter_map(|d| d["id"].as_str()?.parse().ok()).collect();
            self.engine.borrow_mut().select(new);
        }
    }

    /// Copies the selection as a Freegma clipboard payload (create_nodes specs).
    pub(crate) fn copy(&mut self, cx: &mut Context<Self>) {
        let nodes: Vec<Value> = {
            let e = self.engine.borrow();
            e.selection().iter().filter_map(|id| fg_api::tree::node_spec(e.document(), *id)).collect()
        };
        let payload = json!({"freegma": 1, "nodes": nodes});
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(payload.to_string()));
    }

    /// Pastes Freegma layers into the selected frame (or the page). Plain text
    /// becomes a text layer.
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        let svg_files: Vec<PathBuf> = cx
            .read_from_clipboard()
            .map(|item| {
                item.entries()
                    .iter()
                    .filter_map(|e| if let gpui::ClipboardEntry::ExternalPaths(p) = e { Some(p.paths().to_vec()) } else { None })
                    .flatten()
                    .collect()
            })
            .unwrap_or_default();
        let svgs = self.read_svg_files(&svg_files);
        if !svgs.is_empty() {
            return self.import_svgs(svgs, None, cx);
        }
        let images = self.clipboard_images(cx);
        if !images.is_empty() {
            return self.place_images(images, None, cx);
        }
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else { return };
        if crate::image_import::looks_like_svg(&text) {
            return self.import_svgs(vec![(text, None)], None, cx);
        }
        let parent = {
            let e = self.engine.borrow();
            match e.selection() {
                [id] if e.document().get(*id).is_some_and(|n| matches!(n.kind, NodeKind::Frame | NodeKind::Component)) => *id,
                [id] => e.document().get(*id).and_then(|n| n.parent).unwrap_or(e.current_page()),
                _ => e.current_page(),
            }
        };
        let nodes = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v["freegma"] == 1 => v["nodes"].clone(),
            _ => {
                // Plain text: a text layer at the center of the view.
                let b = self.canvas_bounds.get();
                let (x, y) = self.camera.get().screen_to_page(f32::from(b.size.width) as f64 / 2.0, f32::from(b.size.height) as f64 / 2.0);
                let local = self.engine.borrow().document().page_transform(parent).inverse() * KPoint::new(x, y);
                json!([{"type": "TEXT", "x": local.x.round(), "y": local.y.round(), "characters": text}])
            }
        };
        if let Some(r) = self.run(json!({"command": "create_nodes", "parent": parent.to_string(), "nodes": nodes}), cx) {
            let new: Vec<NodeId> = r["created"].as_array().into_iter().flatten().filter_map(|d| d["id"].as_str()?.parse().ok()).collect();
            self.engine.borrow_mut().select(new);
        }
    }

    /// Shift+A: turn the selected frame into an auto layout frame, or wrap
    /// the selection in a new one. Direction and spacing are inferred from
    /// the current arrangement (like Figma).
    pub(crate) fn add_auto_layout(&mut self, cx: &mut Context<Self>) {
        let gesture = self.next_gesture("autolayout");
        let target = {
            let e = self.engine.borrow();
            match e.selection() {
                [id] if e.document().get(*id).is_some_and(|n| n.kind.is_frame_like() && n.props.layout_mode == fg_model::LayoutMode::None) => Some(*id),
                _ => None,
            }
        };
        let (frame, wrapped) = match target {
            Some(f) => (f, false),
            None => {
                let ids: Vec<String> = self.engine.borrow().selection().iter().map(|s| s.to_string()).collect();
                let Some(r) = self.run_merged(json!({"command": "group_nodes", "ids": ids, "type": "FRAME", "name": "Frame"}), Some(&gesture), cx) else { return };
                let Some(id) = r["id"].as_str().and_then(|s| s.parse::<NodeId>().ok()) else { return };
                (id, true)
            }
        };
        let (mode, spacing) = {
            let e = self.engine.borrow();
            let doc = e.document();
            let kids: Vec<Rect> = doc.get(frame).map(|n| n.children.clone()).unwrap_or_default().iter().filter_map(|c| doc.get(*c)).map(|n| Rect::new(n.props.x, n.props.y, n.props.x + n.props.width, n.props.y + n.props.height)).collect();
            let span = |f: fn(&Rect) -> (f64, f64)| kids.iter().map(f).fold((f64::MAX, f64::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
            let (x0, x1) = span(|r| (r.x0, r.x1));
            let (y0, y1) = span(|r| (r.y0, r.y1));
            let vertical = (y1 - y0) >= (x1 - x0);
            let mut sorted = kids.clone();
            sorted.sort_by(|a, b| if vertical { a.y0.total_cmp(&b.y0) } else { a.x0.total_cmp(&b.x0) });
            let gaps: Vec<f64> = sorted.windows(2).map(|w| if vertical { w[1].y0 - w[0].y1 } else { w[1].x0 - w[0].x1 }).filter(|g| *g >= 0.0).collect();
            let spacing = if gaps.is_empty() { 10.0 } else { (gaps.iter().sum::<f64>() / gaps.len() as f64).round() };
            (if vertical { "VERTICAL" } else { "HORIZONTAL" }, spacing)
        };
        // Keep children in visual order inside the flow.
        let mut update = json!({"id": frame.to_string(), "layout_mode": mode, "item_spacing": spacing});
        if wrapped {
            update["layout_sizing_horizontal"] = "HUG".into();
            update["layout_sizing_vertical"] = "HUG".into();
        }
        let order: Vec<String> = {
            let e = self.engine.borrow();
            let doc = e.document();
            let mut kids: Vec<(f64, NodeId)> = doc.get(frame).map(|n| n.children.clone()).unwrap_or_default().iter().filter_map(|c| doc.get(*c)).map(|n| (if mode == "VERTICAL" { n.props.y } else { n.props.x }, n.id)).collect();
            kids.sort_by(|a, b| a.0.total_cmp(&b.0));
            kids.into_iter().map(|(_, id)| id.to_string()).collect()
        };
        self.run_merged(
            json!({"command": "batch", "label": "Add auto layout", "commands": [
                {"command": "move_nodes", "ids": order, "parent": frame.to_string(), "index": 0},
                {"command": "update_nodes", "updates": [update]}
            ]}),
            Some(&gesture),
            cx,
        );
        self.engine.borrow_mut().select(vec![frame]);
    }

    pub(crate) fn zoom_center(&mut self, factor: f64) {
        let mut c = self.camera.get();
        let b = self.canvas_bounds.get();
        c.zoom_at(f32::from(b.size.width) as f64 / 2.0, f32::from(b.size.height) as f64 / 2.0, factor);
        self.camera.set(c);
    }

    /// Ctrl+Alt+M: groups the selection with its bottom-most layer as the mask
    /// (like Figma's "Use as mask"). One undo step.
    pub(crate) fn use_as_mask(&mut self, sel: Vec<String>, cx: &mut Context<Self>) {
        let bottom = {
            let e = self.engine.borrow();
            let doc = e.document();
            let Some(parent) = sel.first().and_then(|s| s.parse().ok()).and_then(|id| doc.get(id)).and_then(|n| n.parent) else { return };
            doc.get(parent).and_then(|p| p.children.iter().find(|c| sel.contains(&c.to_string())).copied())
        };
        let Some(bottom) = bottom else { return };
        self.run(json!({"command": "batch", "label": "Use as mask", "commands": [
            {"command": "group_nodes", "ids": sel, "name": "Mask group"},
            {"command": "update_nodes", "updates": [{"id": bottom.to_string(), "is_mask": true}]},
        ]}), cx);
    }

    /// Tool change from the user: finishes a path being drawn first.
    pub(crate) fn switch_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        // The pen keeps the vector being edited: it adds points and subpaths to it.
        if !(tool == Tool::Pen && self.vector_edit.is_some()) {
            self.vector_edit = None;
        }
        if tool != Tool::Pen {
            self.finish_pen(cx);
        }
        self.set_tool(tool);
    }

    /// Turns the pen path into a VECTOR layer inside the frame under its first
    /// point (or drops it if it has fewer than two points).
    pub(crate) fn finish_pen(&mut self, cx: &mut Context<Self>) {
        let Some(pen) = self.pen.take() else { return };
        if !pen.can_finish() {
            cx.notify();
            return;
        }
        if let Some(t) = pen.target {
            // Continuing a vector (or adding a subpath to it).
            if let Some((mut paths, mut rules)) = self.vector_paths_page(t.id)
                && vedit::apply_pen(&mut paths, &pen)
            {
                rules.resize(paths.len(), fg_model::WindingRule::default());
                let gesture = self.next_gesture("vector");
                self.write_vector(t.id, &paths, &rules, &gesture, cx);
            }
            return;
        }
        let first = pen.anchors[0].p;
        let parent = self.frame_at(first);
        let to_local = self.engine.borrow().document().page_transform(parent).inverse();
        let data = fg_model::path_to_svg(&(to_local * pen.path(None)));
        let r = self.run(json!({"command": "create_nodes", "parent": parent.to_string(),
            "nodes": [{"type": "VECTOR", "vector_paths": [{"data": data}]}]}), cx);
        if let Some(id) = created_id(&r) {
            self.engine.borrow_mut().select(vec![id]);
        }
    }

    // ---- Vector point editing -------------------------------------------------------

    /// A vector's paths as anchors in page coordinates, with their fill rules.
    fn vector_paths_page(&self, id: NodeId) -> Option<(vedit::Paths, Vec<fg_model::WindingRule>)> {
        let e = self.engine.borrow();
        let doc = e.document();
        let n = doc.get(id).filter(|n| n.kind == NodeKind::Vector)?;
        let mut paths = vec![];
        let mut rules = vec![];
        for vp in &n.props.vector_paths {
            paths.push(vedit::from_bez(&vp.parse().ok()?));
            rules.push(vp.winding_rule);
        }
        vedit::transform(&mut paths, doc.page_transform(id));
        Some((paths, rules))
    }

    /// Writes page-space paths back to the vector (the engine then refits its box).
    fn write_vector(&mut self, id: NodeId, paths: &vedit::Paths, rules: &[fg_model::WindingRule], gesture: &str, cx: &mut Context<Self>) {
        let to_local = self.engine.borrow().document().page_transform(id).inverse();
        let vps: Vec<Value> = paths
            .iter()
            .zip(rules)
            .filter(|(subs, _)| !subs.is_empty())
            .map(|(subs, rule)| json!({"data": fg_model::path_to_svg(&(to_local * vedit::to_bez(subs))), "winding_rule": rule}))
            .collect();
        self.run_merged(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "vector_paths": vps}]}), Some(gesture), cx);
    }

    /// Leaves point editing when its vector is gone or no longer the selection.
    fn check_vector_edit(&mut self) {
        if let Some(ve) = &self.vector_edit {
            let e = self.engine.borrow();
            let ok = e.selection() == [ve.id] && e.document().get(ve.id).is_some_and(|n| n.kind == NodeKind::Vector);
            drop(e);
            if !ok {
                self.vector_edit = None;
            }
        }
    }

    /// Enters point editing on a vector; rectangles and ellipses are flattened
    /// into vectors first (keeping their id), like Figma.
    pub(crate) fn enter_vector_edit(&mut self, id: NodeId, cx: &mut Context<Self>) {
        let kind = self.engine.borrow().document().get(id).map(|n| n.kind);
        if matches!(kind, Some(NodeKind::Rectangle | NodeKind::Ellipse)) {
            let locked = self.engine.borrow().document().get(id).is_some_and(|n| n.props.locked);
            if locked || self.run(json!({"command": "flatten_nodes", "ids": [id.to_string()]}), cx).is_none() {
                return;
            }
        } else if kind != Some(NodeKind::Vector) {
            return;
        }
        self.engine.borrow_mut().select(vec![id]);
        self.vector_edit = Some(VectorEdit { id, selected: vec![] });
    }

    /// Snap targets while editing `id`: sibling layers plus the vector's other anchors.
    fn vector_snap_targets(&self, id: NodeId, paths: &vedit::Paths, moving: &[PointRef]) -> Vec<Rect> {
        let parent = self.engine.borrow().document().get(id).and_then(|n| n.parent).unwrap_or(NodeId::ROOT);
        let mut targets = self.snap_targets(parent, &[id]);
        targets.extend(vedit::anchor_targets(paths, moving));
        targets
    }

    /// Mouse down while editing points: grabs a handle, an anchor or a segment
    /// (which gets a new point, or bends with Ctrl), or starts a marquee on empty
    /// space. Returns false when the click hit another layer (point editing ends
    /// and the click selects as usual).
    fn mouse_down_vector(&mut self, ev: &MouseDownEvent, p: KPoint, cx: &mut Context<Self>) -> bool {
        let Some(ve) = self.vector_edit.clone() else { return false };
        let Some((mut paths, rules)) = self.vector_paths_page(ve.id) else {
            self.vector_edit = None;
            return false;
        };
        let r = HANDLE_HIT / self.camera.get().zoom;
        let (shift, ctrl) = (ev.modifiers.shift, ev.modifiers.control || ev.modifiers.platform);
        let gesture = self.next_gesture("vector");
        let handle = vedit::visible_handles(&paths, &ve.selected).into_iter().find(|h| h.3.distance(p) <= r);
        let anchor = vedit::anchors(&paths)
            .map(|(pr, a)| (pr, a.p.distance(p)))
            .filter(|(_, d)| *d <= r)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(pr, _)| pr);
        if let Some((pr, part, _, _)) = handle {
            let targets = self.vector_snap_targets(ve.id, &paths, &[]);
            self.drag = Some(Drag::VectorPoint { id: ve.id, target: pr, part, sel: vec![pr], start: p, paths, rules, gesture, moved: false, collapse: false, targets });
            return true;
        }
        if let Some(pr) = anchor {
            let mut sel = ve.selected.clone();
            let mut collapse = false;
            if shift {
                if !vedit::toggle_selected(&mut sel, pr) {
                    self.vector_edit = Some(VectorEdit { selected: sel, ..ve });
                    return true;
                }
            } else if sel.contains(&pr) {
                collapse = sel.len() > 1;
            } else {
                sel = vec![pr];
            }
            if ev.click_count >= 2 && !shift {
                vedit::toggle_smooth(&mut paths, pr);
                self.write_vector(ve.id, &paths, &rules, &gesture, cx);
            }
            let targets = self.vector_snap_targets(ve.id, &paths, &sel);
            self.vector_edit = Some(VectorEdit { selected: sel.clone(), ..ve.clone() });
            self.drag = Some(Drag::VectorPoint { id: ve.id, target: pr, part: Part::Anchor, sel, start: p, paths, rules, gesture, moved: false, collapse, targets });
            return true;
        }
        if let Some((pr, t, _)) = vedit::nearest_segment(&paths, p, r) {
            if ctrl {
                self.drag = Some(Drag::VectorBend { id: ve.id, seg: pr, t, paths, rules, gesture });
                return true;
            }
            let Some(n) = vedit::insert_anchor(&mut paths, pr, t) else { return true };
            self.write_vector(ve.id, &paths, &rules, &gesture, cx);
            let targets = self.vector_snap_targets(ve.id, &paths, &[n]);
            self.vector_edit = Some(VectorEdit { selected: vec![n], ..ve.clone() });
            self.drag = Some(Drag::VectorPoint { id: ve.id, target: n, part: Part::Anchor, sel: vec![n], start: p, paths, rules, gesture, moved: false, collapse: false, targets });
            return true;
        }
        // Empty space: another layer under the pointer ends point editing; otherwise marquee.
        if self.hit_test(p, false).is_some_and(|h| h != ve.id) {
            self.vector_edit = None;
            return false;
        }
        let base = if shift { ve.selected.clone() } else { vec![] };
        let click_exits = !shift && ve.selected.is_empty();
        self.vector_edit = Some(VectorEdit { selected: base.clone(), ..ve.clone() });
        self.drag = Some(Drag::VectorMarquee { id: ve.id, start: p, current: p, base, paths, click_exits });
        true
    }

    /// Keys while editing points. Returns true when handled.
    fn vector_key(&mut self, key: &str, shift: bool, ctrl: bool, cx: &mut Context<Self>) -> bool {
        let Some(ve) = self.vector_edit.clone() else { return false };
        match key {
            "escape" | "enter" => {
                self.vector_edit = None;
                if self.tool == Tool::Pen {
                    self.set_tool(Tool::Move);
                }
            }
            "a" if ctrl => {
                let Some((paths, _)) = self.vector_paths_page(ve.id) else { return true };
                self.vector_edit = Some(VectorEdit { selected: vedit::all_anchors(&paths), ..ve });
            }
            "backspace" | "delete" => {
                if ve.selected.is_empty() {
                    return true;
                }
                let Some((mut paths, rules)) = self.vector_paths_page(ve.id) else { return true };
                if vedit::delete_anchors(&mut paths, &ve.selected) == vedit::Deleted::Empty {
                    self.vector_edit = None;
                    self.run(json!({"command": "delete_nodes", "ids": [ve.id.to_string()]}), cx);
                } else {
                    let gesture = self.next_gesture("vector");
                    self.write_vector(ve.id, &paths, &rules, &gesture, cx);
                    self.vector_edit = Some(VectorEdit { selected: vec![], ..ve });
                }
            }
            "left" | "right" | "up" | "down" if !ctrl => {
                if ve.selected.is_empty() {
                    return true;
                }
                let Some((mut paths, rules)) = self.vector_paths_page(ve.id) else { return true };
                let step = if shift { 10.0 } else { 1.0 };
                let d = match key {
                    "left" => Vec2::new(-step, 0.0),
                    "right" => Vec2::new(step, 0.0),
                    "up" => Vec2::new(0.0, -step),
                    _ => Vec2::new(0.0, step),
                };
                vedit::move_anchors(&mut paths, &ve.selected, d);
                self.write_vector(ve.id, &paths, &rules, "vector-nudge", cx);
            }
            _ => return false,
        }
        true
    }

    /// Path, anchors (selected ones highlighted) and handle lines to draw while editing points.
    #[allow(clippy::type_complexity)]
    fn vector_preview(&self) -> Option<(kurbo::BezPath, Vec<(KPoint, bool)>, Vec<(KPoint, KPoint)>)> {
        let ve = self.vector_edit.as_ref()?;
        let (paths, _) = self.vector_paths_page(ve.id)?;
        let mut path = kurbo::BezPath::new();
        for subs in &paths {
            path.extend(vedit::to_bez(subs));
        }
        let anchors = vedit::anchors(&paths).map(|(r, a)| (a.p, ve.selected.contains(&r))).collect();
        let handles = vedit::visible_handles(&paths, &ve.selected).into_iter().map(|(_, _, a, h)| (a, h)).collect();
        Some((path, anchors, handles))
    }

    /// The vector the pen edits: the one in point editing or the selected one.
    fn pen_vector(&self) -> Option<NodeId> {
        if let Some(ve) = &self.vector_edit {
            return Some(ve.id);
        }
        let e = self.engine.borrow();
        match e.selection() {
            [id] if e.document().get(*id).is_some_and(|n| n.kind == NodeKind::Vector) => Some(*id),
            _ => None,
        }
    }

    /// Pen press with no path in progress: continues an open subpath of the
    /// vector when pressing its endpoint, or (in point editing) starts a new
    /// subpath in it. Returns true when the press only continued a path (it
    /// adds no point).
    fn begin_pen_on_vector(&mut self, p: KPoint) -> bool {
        let Some(id) = self.pen_vector() else { return false };
        let Some((paths, _)) = self.vector_paths_page(id) else { return false };
        let r = HANDLE_HIT * 1.5 / self.camera.get().zoom;
        if let Some(end) = vedit::endpoint_at(&paths, p, r) {
            self.pen = vedit::begin_continue(&paths, end, id);
            self.engine.borrow_mut().select(vec![id]);
            return self.pen.is_some();
        }
        if self.vector_edit.is_some() {
            self.pen = Some(vedit::begin_new_subpath(id, paths.len().saturating_sub(1)));
        }
        false
    }

    /// Snaps a pen point to the pen's own anchors, the edited vector's anchors and nearby
    /// layers; sets the guides. Shift (45° constraint) and Ctrl turn it off.
    fn pen_snap(&mut self, p: KPoint, m: &gpui::Modifiers) -> KPoint {
        self.guides.clear();
        if m.shift || m.control || m.platform {
            return p;
        }
        let mut targets = vec![];
        if let Some(pen) = &self.pen {
            targets.extend(pen.anchors.iter().map(|a| Rect::from_points(a.p, a.p)));
            if let Some(t) = &pen.target
                && let Some((paths, _)) = self.vector_paths_page(t.id)
            {
                targets.extend(vedit::anchor_targets(&paths, &[]));
            }
        }
        let parent = self.frame_at(p);
        let exclude: Vec<NodeId> = self.pen.as_ref().and_then(|pen| pen.target).map(|t| t.id).into_iter().collect();
        targets.extend(self.snap_targets(parent, &exclude));
        let (q, guides) = crate::snap::snap_point(p, &targets, self.snap_tolerance());
        self.guides = guides;
        q
    }

    pub(crate) fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.cursor = match tool {
            Tool::Move => CursorStyle::Arrow,
            Tool::Hand => CursorStyle::OpenHand,
            Tool::Text => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        };
    }

    // ---- Mouse --------------------------------------------------------------------

    fn on_scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(px(20.));
        let mut c = self.camera.get();
        if ev.modifiers.control || ev.modifiers.platform {
            let o = self.canvas_bounds.get().origin;
            let (x, y) = (f32::from(ev.position.x - o.x) as f64, f32::from(ev.position.y - o.y) as f64);
            c.zoom_at(x, y, (f32::from(d.y) as f64 * 0.01).exp());
        } else if ev.modifiers.shift {
            c.pan_x += f32::from(d.y) as f64;
        } else {
            c.pan_x += f32::from(d.x) as f64;
            c.pan_y += f32::from(d.y) as f64;
        }
        self.camera.set(c);
        cx.notify();
    }

    /// Touchpad pinch: spread the fingers to zoom in, pinch to zoom out.
    fn on_pinch(&mut self, ev: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let o = self.canvas_bounds.get().origin;
        let (x, y) = (f32::from(ev.position.x - o.x) as f64, f32::from(ev.position.y - o.y) as f64);
        // Wayland reports the change of an absolute scale (1.0 at the start).
        if ev.phase != gpui::TouchPhase::Moved {
            self.pinch_scale = 1.0;
            return;
        }
        let prev = self.pinch_scale;
        self.pinch_scale = (prev + ev.delta as f64).max(0.01);
        let mut c = self.camera.get();
        c.zoom_at(x, y, self.pinch_scale / prev);
        self.camera.set(c);
        cx.notify();
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pan = ev.button == MouseButton::Middle || (ev.button == MouseButton::Left && (self.space_down || self.tool == Tool::Hand));
        if pan {
            self.drag = Some(Drag::Pan { last: ev.position });
            self.cursor = CursorStyle::ClosedHand;
            window.focus(&self.focus, cx);
            return;
        }
        if ev.button != MouseButton::Left {
            return;
        }
        let p = self.page_point(ev.position);

        // Clicks inside the text being edited go to the text editor.
        if let Some((edit, _)) = &self.text_edit {
            let id = edit.read(cx).node;
            let local = self.text_local(id, ev.position);
            let inside = self.engine.borrow().document().get(id).is_some_and(|n| n.local_rect().inflate(4.0, 4.0).contains(local));
            if inside {
                let edit = edit.clone();
                edit.update(cx, |e, cx| e.mouse_down(local.x, local.y, ev.modifiers.shift, ev.click_count, cx));
                self.drag = Some(Drag::Text);
                return;
            }
            self.stop_text_edit(window, cx);
        }
        window.focus(&self.focus, cx);
        if self.pen.is_none() && self.guide_mouse_down(ev) {
            cx.notify();
            return;
        }

        match self.tool {
            Tool::Pen => {
                if self.pen.is_none() && self.begin_pen_on_vector(p) {
                    cx.notify();
                    return;
                }
                let p = match &self.pen {
                    Some(pen) if ev.modifiers.shift => pen.constrain_point(p),
                    _ => self.pen_snap(p, &ev.modifiers),
                };
                let zoom = self.camera.get().zoom;
                let pen = self.pen.get_or_insert_with(Default::default);
                let near_first = pen.anchors.first().is_some_and(|a| (a.p - p).hypot() * zoom <= HANDLE_HIT * 1.5);
                pen.press(p, near_first);
                if pen.target.is_none() {
                    self.engine.borrow_mut().select(vec![]);
                }
                cx.notify();
            }
            Tool::Frame | Tool::Rectangle | Tool::Ellipse => {
                let parent = self.frame_at(p);
                let local = self.engine.borrow().document().page_transform(parent).inverse() * p;
                let gesture = self.next_gesture("create");
                let ty = self.tool.node_type().expect("shape tool");
                let r = self.run_merged(
                    json!({"command": "create_nodes", "parent": parent.to_string(), "nodes": [{"type": ty, "x": local.x.round(), "y": local.y.round(), "width": 0, "height": 0}]}),
                    Some(&gesture),
                    cx,
                );
                if let Some(id) = created_id(&r) {
                    self.engine.borrow_mut().select(vec![id]);
                    let targets = self.snap_targets(parent, &[id]);
                    self.drag = Some(Drag::Create { id, start: local, gesture, targets });
                }
            }
            Tool::Text => {
                let parent = self.frame_at(p);
                let local = self.engine.borrow().document().page_transform(parent).inverse() * p;
                let gesture = self.next_gesture("text");
                let r = self.run_merged(
                    json!({"command": "create_nodes", "parent": parent.to_string(), "nodes": [{"type": "TEXT", "x": local.x.round(), "y": local.y.round(), "characters": ""}]}),
                    Some(&gesture),
                    cx,
                );
                if let Some(id) = created_id(&r) {
                    self.set_tool(Tool::Move);
                    self.start_text_edit(id, gesture, false, window, cx);
                }
            }
            Tool::Move | Tool::Hand => {
                if !self.mouse_down_paint(p, cx) && !self.mouse_down_vector(ev, p, cx) {
                    self.mouse_down_select(ev, p, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Right click on the canvas: select what's under the mouse (unless it's
    /// already selected) and open the context menu.
    fn on_right_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.stop_text_edit(window, cx);
        self.finish_pen(cx);
        self.vector_edit = None;
        let p = self.page_point(ev.position);
        let hit = self.frame_label_at(ev.position).or_else(|| self.hit_test(p, ev.modifiers.control || ev.modifiers.platform)).or_else(|| self.selected_frame_at(p));
        {
            let mut e = self.engine.borrow_mut();
            match hit {
                Some(id) if !e.selection().contains(&id) => e.select(vec![id]),
                None => e.select(vec![]),
                _ => {}
            }
        }
        let entries = if self.engine.borrow().selection().is_empty() { crate::context_menu::canvas_menu() } else { crate::context_menu::selection_menu() };
        self.open_context_menu(ev.position, entries, cx);
    }

    fn mouse_down_select(&mut self, ev: &MouseDownEvent, p: KPoint, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.handle_at_many(ev.position) {
            let union = self.selection_union().expect("multi-selection");
            let starts: Vec<(NodeId, Rect, Affine)> = {
                let e = self.engine.borrow();
                let doc = e.document();
                e.selection()
                    .iter()
                    .filter_map(|id| {
                        let n = doc.get(*id)?;
                        let parent_t = n.parent.map_or(Affine::IDENTITY, |pp| doc.page_transform(pp));
                        Some((*id, doc.page_bounds(*id)?, parent_t))
                    })
                    .collect()
            };
            let ids: Vec<NodeId> = starts.iter().map(|s| s.0).collect();
            let parent = self.engine.borrow().document().get(ids[0]).and_then(|n| n.parent).unwrap_or(NodeId::ROOT);
            let targets = self.snap_targets(parent, &ids);
            let gesture = self.next_gesture("resize");
            self.drag = Some(Drag::ResizeMany { handle, union, starts, gesture, targets });
            return;
        }
        if let Some((id, handle)) = self.handle_at(ev.position) {
            let (start, parent_t) = {
                let e = self.engine.borrow();
                let doc = e.document();
                let n = doc.get(id).expect("selected");
                (n.props.clone(), n.parent.map_or(Affine::IDENTITY, |pp| doc.page_transform(pp)))
            };
            let gesture = self.next_gesture("resize");
            let parent = self.engine.borrow().document().get(id).and_then(|n| n.parent).unwrap_or(NodeId::ROOT);
            let targets = self.snap_targets(parent, &[id]);
            self.drag = Some(Drag::Resize { id, handle, start, parent_t, gesture, targets });
            return;
        }
        let ctrl = ev.modifiers.control || ev.modifiers.platform;
        let double = ev.click_count >= 2;
        let hit = match self.frame_label_at(ev.position) {
            Some(frame) => Some(frame),
            None => self.hit_test(p, ctrl || double).or_else(|| self.selected_frame_at(p)),
        };
        if double && let Some(id) = hit {
            let kind = self.engine.borrow().document().get(id).map(|n| n.kind);
            if kind == Some(NodeKind::Text) {
                let key = self.next_gesture("text");
                self.start_text_edit(id, key, false, window, cx);
                if let Some((edit, _)) = &self.text_edit {
                    let local = self.text_local(id, ev.position);
                    edit.clone().update(cx, |e, cx| e.mouse_down(local.x, local.y, false, 2, cx));
                }
                return;
            }
            if matches!(kind, Some(NodeKind::Vector | NodeKind::Rectangle | NodeKind::Ellipse)) {
                self.enter_vector_edit(id, cx);
                return;
            }
        }
        let mut engine = self.engine.borrow_mut();
        let mut sel = engine.selection().to_vec();
        match hit {
            Some(id) if ev.modifiers.shift => {
                if let Some(i) = sel.iter().position(|s| *s == id) {
                    sel.remove(i);
                } else {
                    sel.push(id);
                }
            }
            Some(id) if !sel.contains(&id) => sel = vec![id],
            Some(_) => {}
            None => {
                if !ev.modifiers.shift {
                    sel.clear();
                }
                engine.select(sel);
                drop(engine);
                self.drag = Some(Drag::Marquee { start: p, current: p });
                return;
            }
        }
        engine.select(sel.clone());
        drop(engine);
        let gesture = self.next_gesture("move");
        if hit.is_some() && ev.modifiers.alt && !ev.modifiers.shift {
            // Alt+drag: duplicate in place and drag the copies (one undo step).
            let ids: Vec<String> = sel.iter().map(|s| s.to_string()).collect();
            if let Some(r) = self.run_merged(json!({"command": "duplicate_nodes", "ids": ids}), Some(&gesture), cx) {
                sel = r["duplicated"].as_array().into_iter().flatten().filter_map(|d| d["id"].as_str()?.parse().ok()).collect();
                self.engine.borrow_mut().select(sel.clone());
            }
        }
        let engine = self.engine.borrow();
        if hit.is_some() && !ev.modifiers.shift {
            let doc = engine.document();
            let origins = sel
                .iter()
                .filter_map(|id| doc.get(*id))
                .filter(|n| !n.props.locked)
                .map(|n| (n.id, n.props.x, n.props.y))
                .collect();
            let start_bounds = sel.iter().filter_map(|id| doc.page_bounds(*id)).reduce(|a, b| a.union(b));
            let parent = sel.first().and_then(|id| doc.get(*id)).and_then(|n| n.parent).unwrap_or(NodeId::ROOT);
            drop(engine);
            let in_flow = {
                let e = self.engine.borrow();
                let doc = e.document();
                doc.get(parent).is_some_and(|pp| matches!(pp.kind, NodeKind::Frame | NodeKind::Component) && pp.props.layout_mode != fg_model::LayoutMode::None)
                    && sel.iter().all(|id| doc.get(*id).is_some_and(|n| n.parent == Some(parent) && n.props.layout_positioning == fg_model::LayoutPositioning::Auto))
            };
            if in_flow {
                self.drag = Some(Drag::Reorder { parent, ids: sel.clone(), index: None, gesture });
                return;
            }
            let targets = self.snap_targets(parent, &sel);
            self.drag = Some(Drag::Move { start: p, origins, gesture, start_bounds, targets });
        }
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.page_point(ev.position);
        let shift = ev.modifiers.shift;
        if self.drag.is_none()
            && let Some(pen) = &self.pen
        {
            let target = if pen.dragging {
                p
            } else if shift {
                pen.constrain_point(p)
            } else {
                self.pen_snap(p, &ev.modifiers)
            };
            if let Some(pen) = &mut self.pen {
                pen.moved(target, shift, ev.modifiers.alt);
            }
            cx.notify();
            return;
        }
        match self.drag.take() {
            Some(Drag::Pan { last }) => {
                let mut c = self.camera.get();
                c.pan_x += f32::from(ev.position.x - last.x) as f64;
                c.pan_y += f32::from(ev.position.y - last.y) as f64;
                self.camera.set(c);
                self.drag = Some(Drag::Pan { last: ev.position });
                cx.notify();
            }
            Some(Drag::Move { start, origins, gesture, start_bounds, targets }) => {
                let (dx, dy) = ((p.x - start.x).round(), (p.y - start.y).round());
                let (mut dx, mut dy) = if shift { if dx.abs() > dy.abs() { (dx, 0.0) } else { (0.0, dy) } } else { (dx, dy) };
                self.guides.clear();
                // Ctrl disables snapping.
                if let Some(b) = start_bounds
                    && !(ev.modifiers.control || ev.modifiers.platform)
                {
                    let (sx, sy, guides) = crate::snap::snap_rect(b + Vec2::new(dx, dy), &targets, self.snap_tolerance());
                    dx += if shift && dx == 0.0 { 0.0 } else { sx };
                    dy += if shift && dy == 0.0 { 0.0 } else { sy };
                    self.guides = guides;
                }
                let updates: Vec<_> = origins.iter().map(|(id, ox, oy)| json!({"id": id.to_string(), "x": ox + dx, "y": oy + dy})).collect();
                self.run_merged(json!({"command": "update_nodes", "updates": updates}), Some(&gesture), cx);
                self.drag = Some(Drag::Move { start, origins, gesture, start_bounds, targets });
            }
            Some(Drag::Create { id, start, gesture, targets }) => {
                let parent_t = {
                    let e = self.engine.borrow();
                    e.document().get(id).and_then(|n| n.parent).map_or(Affine::IDENTITY, |pp| e.document().page_transform(pp))
                };
                let (p, guides) = if ev.modifiers.control { (p, vec![]) } else { crate::snap::snap_point(p, &targets, self.snap_tolerance()) };
                self.guides = guides;
                let local = parent_t.inverse() * p;
                let (mut w, mut h) = ((local.x - start.x).abs().round(), (local.y - start.y).abs().round());
                if shift {
                    w = w.max(h);
                    h = w;
                }
                let x = if local.x < start.x { start.x - w } else { start.x };
                let y = if local.y < start.y { start.y - h } else { start.y };
                self.run_merged(
                    json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "x": x.round(), "y": y.round(), "width": w, "height": h}]}),
                    Some(&gesture),
                    cx,
                );
                self.drag = Some(Drag::Create { id, start, gesture, targets });
            }
            Some(Drag::Resize { id, handle, start, parent_t, gesture, targets }) => {
                let (p, guides) = if start.rotation == 0.0 && !ev.modifiers.control {
                    crate::snap::snap_point(p, &targets, self.snap_tolerance())
                } else {
                    (p, vec![])
                };
                self.guides = guides;
                let m = parent_t.inverse() * p;
                let mut update = resize(&start, handle, m, shift);
                update["id"] = id.to_string().into();
                let is_text = self.engine.borrow().document().get(id).is_some_and(|n| n.kind == NodeKind::Text);
                if is_text {
                    update["text_auto_resize"] = if handle.moves_y() { "NONE".into() } else { "HEIGHT".into() };
                }
                self.run_merged(json!({"command": "update_nodes", "updates": [update]}), Some(&gesture), cx);
                self.drag = Some(Drag::Resize { id, handle, start, parent_t, gesture, targets });
            }
            Some(Drag::ResizeMany { handle, union, starts, gesture, targets }) => {
                let (p, guides) = if ev.modifiers.control { (p, vec![]) } else { crate::snap::snap_point(p, &targets, self.snap_tolerance()) };
                self.guides = guides;
                let box_props = fg_model::Props { x: union.x0, y: union.y0, width: union.width(), height: union.height(), ..Default::default() };
                let v = resize(&box_props, handle, p, shift);
                let nu = Rect::new(v["x"].as_f64().unwrap_or(0.0), v["y"].as_f64().unwrap_or(0.0), 0.0, 0.0);
                let (nw, nh) = (v["width"].as_f64().unwrap_or(1.0), v["height"].as_f64().unwrap_or(1.0));
                let sx = nw / union.width().max(1.0);
                let sy = nh / union.height().max(1.0);
                let updates: Vec<Value> = starts
                    .iter()
                    .map(|(id, r, parent_t)| {
                        let x0 = nu.x0 + (r.x0 - union.x0) * sx;
                        let y0 = nu.y0 + (r.y0 - union.y0) * sy;
                        let local = parent_t.inverse() * KPoint::new(x0, y0);
                        json!({"id": id.to_string(), "x": local.x.round(), "y": local.y.round(),
                            "width": (r.width() * sx).max(1.0).round(), "height": (r.height() * sy).max(1.0).round()})
                    })
                    .collect();
                self.run_merged(json!({"command": "update_nodes", "updates": updates}), Some(&gesture), cx);
                self.drag = Some(Drag::ResizeMany { handle, union, starts, gesture, targets });
            }
            Some(Drag::Reorder { parent, ids, gesture, .. }) => {
                let index = self.flow_index(parent, &ids, p);
                self.drag = Some(Drag::Reorder { parent, ids, index: Some(index), gesture });
                cx.notify();
            }
            Some(Drag::Marquee { start, .. }) => {
                self.drag = Some(Drag::Marquee { start, current: p });
                cx.notify();
            }
            Some(Drag::VectorPoint { id, target, part, sel, start, paths, rules, gesture, mut moved, collapse, targets }) => {
                let d = p - start;
                // A small jitter on a click doesn't move the point.
                moved |= d.hypot() * self.camera.get().zoom >= 2.0;
                if moved {
                    let mut new = paths.clone();
                    self.guides.clear();
                    match part {
                        Part::Anchor => {
                            let mut d = Vec2::new(d.x.round(), d.y.round());
                            if shift {
                                d = if d.x.abs() > d.y.abs() { Vec2::new(d.x, 0.0) } else { Vec2::new(0.0, d.y) };
                            }
                            // Snap the dragged anchor (Ctrl disables it).
                            if !(ev.modifiers.control || ev.modifiers.platform)
                                && let Some(a) = vedit::get(&paths, target)
                            {
                                let moving = Rect::from_points(a.p + d, a.p + d);
                                let (sx, sy, guides) = crate::snap::snap_rect(moving, &targets, self.snap_tolerance());
                                d += Vec2::new(if shift && d.x == 0.0 { 0.0 } else { sx }, if shift && d.y == 0.0 { 0.0 } else { sy });
                                self.guides = guides;
                            }
                            vedit::move_anchors(&mut new, &sel, d);
                        }
                        _ => {
                            let anchor = vedit::get(&paths, target).map_or(p, |a| a.p);
                            let to = if shift { anchor + crate::pen::snap_45(p - anchor) } else { p };
                            vedit::move_handle(&mut new, target, part, to, ev.modifiers.alt);
                        }
                    }
                    self.write_vector(id, &new, &rules, &gesture, cx);
                }
                self.drag = Some(Drag::VectorPoint { id, target, part, sel, start, paths, rules, gesture, moved, collapse, targets });
            }
            Some(Drag::VectorMarquee { id, start, base, paths, click_exits, .. }) => {
                let rect = Rect::from_points(start, p);
                let mut sel = base.clone();
                for r in vedit::anchors_in_rect(&paths, rect) {
                    if !sel.contains(&r) {
                        sel.push(r);
                    }
                }
                self.vector_edit = Some(VectorEdit { id, selected: sel });
                self.drag = Some(Drag::VectorMarquee { id, start, current: p, base, paths, click_exits });
                cx.notify();
            }
            Some(Drag::Paint(d)) => self.drag_paint(d, p, shift, cx),
            Some(Drag::VectorBend { id, seg, t, paths, rules, gesture }) => {
                let mut new = paths.clone();
                vedit::bend_segment(&mut new, seg, t, p);
                self.write_vector(id, &new, &rules, &gesture, cx);
                self.drag = Some(Drag::VectorBend { id, seg, t, paths, rules, gesture });
            }
            Some(Drag::Text) => {
                if let Some((edit, _)) = &self.text_edit {
                    let id = edit.read(cx).node;
                    let local = self.text_local(id, ev.position);
                    edit.clone().update(cx, |e, cx| e.mouse_drag(local.x, local.y, cx));
                }
                self.drag = Some(Drag::Text);
            }
            Some(Drag::Guide { index, guide }) => {
                self.guide_mouse_move(index, guide, ev.position);
                cx.notify();
            }
            None => {
                // Hover feedback.
                let guide_cursor = if self.pen.is_none() && self.handle_at(ev.position).is_none() { self.guide_cursor(ev.position) } else { None };
                let cursor = if self.space_down || self.tool == Tool::Hand {
                    CursorStyle::OpenHand
                } else if let Some(c) = guide_cursor {
                    c
                } else if self.tool == Tool::Move {
                    match self.handle_at(ev.position).map(|(_, h)| h).or_else(|| self.handle_at_many(ev.position)) {
                        Some(h) => h.cursor(),
                        None if self.text_edit.as_ref().is_some_and(|(e, _)| {
                            let id = e.read(cx).node;
                            let local = self.text_local(id, ev.position);
                            self.engine.borrow().document().get(id).is_some_and(|n| n.local_rect().contains(local))
                        }) => CursorStyle::IBeam,
                        None => CursorStyle::Arrow,
                    }
                } else {
                    self.cursor
                };
                if cursor != self.cursor {
                    self.cursor = cursor;
                    cx.notify();
                }
            }
        }
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.guides.clear();
        if self.drag.is_none()
            && let Some(pen) = &mut self.pen
            && pen.dragging
        {
            if pen.release() {
                self.finish_pen(cx);
                self.set_tool(Tool::Move);
            }
            cx.notify();
            return;
        }
        match self.drag.take() {
            Some(Drag::Reorder { parent, ids, index: Some(index), gesture }) => {
                // Flow index (among siblings that stay) → index in the children list.
                let target = {
                    let e = self.engine.borrow();
                    let doc = e.document();
                    let flow = flow_siblings(doc, parent, &ids);
                    let children: Vec<NodeId> = doc.get(parent).map(|n| n.children.iter().copied().filter(|c| !ids.contains(c)).collect()).unwrap_or_default();
                    match flow.get(index) {
                        Some(sib) => children.iter().position(|c| c == sib).unwrap_or(children.len()),
                        None => children.len(),
                    }
                };
                let ids_s: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
                self.run_merged(json!({"command": "move_nodes", "ids": ids_s, "parent": parent.to_string(), "index": target}), Some(&gesture), cx);
            }
            Some(Drag::Create { id, gesture, .. }) => {
                let tiny = self.engine.borrow().document().get(id).is_some_and(|n| n.props.width < 2.0 && n.props.height < 2.0);
                if tiny {
                    // A click creates a default-sized shape.
                    self.run_merged(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "width": 100, "height": 100}]}), Some(&gesture), cx);
                }
                self.set_tool(Tool::Move);
            }
            Some(Drag::Marquee { start, current }) => {
                let rect = Rect::from_points(start, current);
                if rect.area() > 0.0 {
                    let mut engine = self.engine.borrow_mut();
                    let doc = engine.document();
                    let page = engine.current_page();
                    let mut sel: Vec<NodeId> = if ev.modifiers.shift { engine.selection().to_vec() } else { vec![] };
                    for c in doc.get(page).map(|p| p.children.clone()).unwrap_or_default() {
                        let n = doc.get(c).expect("child");
                        if n.props.visible && !n.props.locked && doc.page_bounds(c).is_some_and(|b| b.intersect(rect).area() > 0.0) && !sel.contains(&c) {
                            sel.push(c);
                        }
                    }
                    engine.select(sel);
                }
            }
            Some(Drag::VectorPoint { target, moved: false, collapse: true, id, .. }) => {
                // A click on one of several selected anchors selects just that one.
                self.vector_edit = Some(VectorEdit { id, selected: vec![target] });
            }
            Some(Drag::VectorMarquee { id, start, current, click_exits: true, .. }) if (current - start).hypot() * self.camera.get().zoom < 2.0 => {
                // A click on empty space with nothing selected leaves point editing.
                let _ = id;
                self.vector_edit = None;
                self.engine.borrow_mut().select(vec![]);
            }
            Some(Drag::Text) => {
                if let Some((edit, _)) = &self.text_edit {
                    edit.clone().update(cx, |e, _| e.mouse_up());
                }
            }
            Some(Drag::Guide { index, guide }) => self.guide_mouse_up(index, guide, ev.position, cx),
            Some(Drag::Pan { .. }) => {
                self.cursor = if self.space_down || self.tool == Tool::Hand { CursorStyle::OpenHand } else { CursorStyle::Arrow };
            }
            _ => {}
        }
        cx.notify();
    }

    // ---- Canvas element -------------------------------------------------------------

    /// Selection outlines, handles, marquee and agent highlights.
    fn overlays(&mut self) -> (Vec<Overlay>, Vec<KPoint>, Option<Rect>, Option<(KPoint, String)>, bool) {
        let engine = self.engine.borrow();
        let doc = engine.document();
        let page = engine.current_page();
        let corners = |id: NodeId| -> Option<[KPoint; 4]> {
            let n = doc.get(id)?;
            if doc.page_of(id) != Some(page) || matches!(n.kind, NodeKind::Page | NodeKind::Document) {
                return None;
            }
            let t = doc.page_transform(id);
            let r = n.local_rect();
            Some([t * KPoint::new(r.x0, r.y0), t * KPoint::new(r.x1, r.y0), t * KPoint::new(r.x1, r.y1), t * KPoint::new(r.x0, r.y1)])
        };
        let mut out = vec![];
        let now = Instant::now();
        let mut animating = false;
        for a in engine.activity() {
            if !a.author.starts_with("agent") {
                continue;
            }
            let seen = *self.activity_seen.entry(a.seq).or_insert(now);
            if now.duration_since(seen) > AGENT_HIGHLIGHT {
                continue;
            }
            animating = true;
            let name: SharedString = a.author.trim_start_matches("agent:").to_string().into();
            let mut labeled = false;
            for id in &a.nodes {
                if a.nodes.iter().any(|other| other != id && doc.is_ancestor(*other, *id)) {
                    continue;
                }
                if let Some(c) = corners(*id) {
                    out.push(Overlay { corners: c, color: AGENT, width: 2.0, label: (!labeled).then(|| name.clone()), dashed: false });
                    labeled = true;
                }
            }
        }
        // Component sets live at the top levels; don't scan the whole page every frame.
        let near_top: Vec<NodeId> = doc
            .get(page)
            .map(|p| p.children.iter().flat_map(|c| std::iter::once(*c).chain(doc.get(*c).map(|n| n.children.clone()).unwrap_or_default())).collect())
            .unwrap_or_default();
        for id in near_top {
            if doc.get(id).is_some_and(|n| n.kind == NodeKind::ComponentSet && n.props.visible)
                && let Some(c) = corners(id)
            {
                out.push(Overlay { corners: c, color: COMPONENT, width: 1.0, label: None, dashed: true });
            }
        }
        let editing = self.text_edit.is_some() || self.vector_edit.is_some();
        let vector_id = self.vector_edit.as_ref().map(|v| v.id);
        for id in engine.selection() {
            if Some(*id) != vector_id
                && let Some(c) = corners(*id)
            {
                let purple = doc.get(*id).is_some_and(|n| matches!(n.kind, NodeKind::Component | NodeKind::Instance | NodeKind::ComponentSet));
                out.push(Overlay { corners: c, color: if purple { COMPONENT } else { ACCENT }, width: if editing { 1.0 } else { 1.5 }, label: None, dashed: false });
            }
        }
        // Handles and size label for a single selection.
        let mut handles = vec![];
        let mut size_label = None;
        if let [id] = engine.selection()
            && !editing
            && let Some(n) = doc.get(*id)
            && corners(*id).is_some()
        {
            let t = doc.page_transform(*id);
            let (w, h) = (n.props.width, n.props.height);
            handles = Handle::ALL.iter().map(|hd| {
                let (fx, fy) = hd.pos();
                t * KPoint::new(fx * w, fy * h)
            }).collect();
            let b = doc.page_bounds(*id).expect("layer");
            size_label = Some((KPoint::new(b.center().x, b.y1), format!("{} × {}", fmt(w), fmt(h))));
        }
        if engine.selection().len() > 1 && !editing {
            let page_sel: Vec<Rect> = engine.selection().iter().filter(|id| doc.page_of(**id) == Some(page)).filter_map(|id| doc.page_bounds(*id)).collect();
            if let Some(u) = page_sel.into_iter().reduce(|a, b| a.union(b)) {
                out.push(Overlay {
                    corners: [KPoint::new(u.x0, u.y0), KPoint::new(u.x1, u.y0), KPoint::new(u.x1, u.y1), KPoint::new(u.x0, u.y1)],
                    color: ACCENT,
                    width: 1.0,
                    label: None,
                    dashed: false,
                });
                handles = Handle::ALL.iter().map(|hd| {
                    let (fx, fy) = hd.pos();
                    KPoint::new(u.x0 + fx * u.width(), u.y0 + fy * u.height())
                }).collect();
                size_label = Some((KPoint::new(u.center().x, u.y1), format!("{} × {}", fmt(u.width()), fmt(u.height()))));
            }
        }
        if let Some(Drag::Reorder { parent, ids, index: Some(index), .. }) = &self.drag
            && let Some(pn) = doc.get(*parent)
        {
            let pp = &pn.props;
            let horizontal = pp.layout_mode == fg_model::LayoutMode::Horizontal;
            let sibs: Vec<Rect> = flow_siblings(doc, *parent, ids)
                .iter()
                .filter_map(|id| doc.get(*id))
                .map(|n| Rect::new(n.props.x, n.props.y, n.props.x + n.props.width, n.props.y + n.props.height))
                .collect();
            let half = pp.item_spacing / 2.0;
            let pos = match (sibs.get(*index), sibs.last()) {
                (Some(r), _) => if horizontal { r.x0 - half } else { r.y0 - half },
                (None, Some(r)) => if horizontal { r.x1 + half } else { r.y1 + half },
                (None, None) => if horizontal { pp.padding_left } else { pp.padding_top },
            };
            let t = doc.page_transform(*parent);
            let (a, b) = if horizontal {
                (KPoint::new(pos, pp.padding_top), KPoint::new(pos, pp.height - pp.padding_bottom))
            } else {
                (KPoint::new(pp.padding_left, pos), KPoint::new(pp.width - pp.padding_right, pos))
            };
            let (a, b) = (t * a, t * b);
            out.push(Overlay { corners: [a, b, b, a], color: ACCENT, width: 2.0, label: None, dashed: false });
        }
        let marquee = match &self.drag {
            Some(Drag::Marquee { start, current }) | Some(Drag::VectorMarquee { start, current, .. }) => Some(Rect::from_points(*start, *current)),
            _ => None,
        };
        (out, handles, marquee, size_label, animating)
    }

    fn canvas_element(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.check_vector_edit();
        self.check_paint_edit();
        let paint_overlay = self.paint_overlay();
        let (overlays, handles, marquee, size_label, animating) = self.overlays();
        let labels: Vec<(KPoint, String, u32)> = {
            let e = self.engine.borrow();
            let doc = e.document();
            doc.get(e.current_page())
                .map(|p| p.children.clone())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|c| doc.get(c))
                .filter(|n| n.kind.is_frame_like() && n.props.visible)
                .map(|n| {
                    let (glyph, color) = match n.kind {
                        NodeKind::Component => ("❖ ", COMPONENT),
                        NodeKind::Instance => ("◇ ", COMPONENT),
                        NodeKind::ComponentSet => ("◈ ", COMPONENT),
                        _ => ("", TEXT_FRAME_LABEL),
                    };
                    (KPoint::new(n.props.x, n.props.y), format!("{glyph}{}", n.props.name), color)
                })
                .collect()
        };
        if animating {
            self.wake_after(Duration::from_millis(250), cx);
        }
        let pen_preview = self.pen.as_ref().map(|pen| {
            let path = pen.path(if pen.dragging { None } else { pen.hover });
            let anchors: Vec<(KPoint, bool)> = pen.anchors.iter().enumerate().map(|(i, a)| (a.p, i == 0)).collect();
            let handles: Vec<(KPoint, KPoint)> = pen
                .anchors
                .iter()
                .flat_map(|a| [a.handle_in, a.handle_out].into_iter().flatten().map(move |h| (a.p, h)))
                .collect();
            (path, anchors, handles)
        });
        let pen_preview = pen_preview.or_else(|| self.vector_preview());
        let guides = self.guides.clone();
        let engine = self.engine.clone();
        let camera = self.camera.get();
        let (page_guides, dragging_guide) = {
            let e = engine.borrow();
            let g = e.document().get(e.current_page()).map(|p| p.props.guides.clone()).unwrap_or_default();
            match &self.drag {
                // The guide being moved is drawn at its new position only.
                Some(Drag::Guide { index, guide }) => (g.into_iter().enumerate().filter(|(i, _)| Some(*i) != *index).map(|(_, g)| g).collect::<Vec<_>>(), Some(*guide)),
                _ => (g, None),
            }
        };
        let rulers_selection = self.show_rulers.then(|| {
            let e = engine.borrow();
            e.selection().iter().filter_map(|id| e.document().page_bounds(*id)).reduce(|a, b| a.union(b))
        });
        let grids = if self.show_grids {
            let b = self.canvas_bounds.get();
            let (x0, y0) = camera.screen_to_page(0.0, 0.0);
            let (x1, y1) = camera.screen_to_page(f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
            let e = engine.borrow();
            crate::layout_ui::grid_quads(e.document(), e.current_page(), kurbo::Rect::new(x0, y0, x1, y1))
        } else {
            vec![]
        };
        let tiles = self.tiles.clone();
        let canvas_bounds = self.canvas_bounds.clone();
        let text_edit = self.text_edit.as_ref().map(|(e, _)| e.clone());
        if let Some(edit) = &text_edit {
            let id = edit.read(cx).node;
            let t = self.page_to_window() * engine.borrow().document().page_transform(id);
            let zoom = camera.zoom;
            edit.update(cx, |e, _| {
                e.to_window = t;
                e.zoom = zoom;
            });
        }
        canvas(
            move |bounds, _, _| canvas_bounds.set(bounds),
            move |bounds, _, window, cx| {
                let incomplete = {
                    let engine = engine.borrow();
                    let doc = engine.document();
                    let page = engine.current_page();
                    let bg = fg_api::page_background(doc, page);
                    canvas::paint_document(&mut tiles.borrow_mut(), doc, page, bg, &camera, bounds, window)
                };
                crate::layout_ui::paint_grids(&grids, &camera, bounds, window);
                canvas::paint_overlays(&overlays, &camera, bounds, window, cx);
                canvas::paint_frame_labels(&labels, &camera, bounds, window, cx);
                canvas::paint_guides(&guides, &camera, bounds, window);
                crate::rulers::paint_guides(&page_guides, dragging_guide, &camera, bounds, window, cx);
                canvas::paint_handles(&handles, marquee, size_label.as_ref(), &camera, bounds, window, cx);
                if let Some((path, anchors, pen_handles)) = &pen_preview {
                    canvas::paint_pen(path, anchors, pen_handles, &camera, bounds, window);
                }
                if let Some(o) = &paint_overlay {
                    canvas::paint_paint_edit(o, &camera, bounds, window);
                }
                if let Some(edit) = &text_edit {
                    let focus = edit.read(cx).focus.clone();
                    window.handle_input(&focus, ElementInputHandler::new(bounds, edit.clone()), cx);
                    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| edit.read(cx).paint(window));
                }
                if let Some(sel) = rulers_selection {
                    crate::rulers::paint_rulers(&camera, bounds, sel, window, cx);
                }
                // Workers wake the editor when tiles are ready; nothing to schedule here.
                let _ = incomplete;
            },
        )
        .size_full()
        .into_any_element()
    }

    /// Invisible element that owns the text editor's focus and key bindings.
    fn text_edit_keys(&self, window: &mut Window, cx: &gpui::App) -> Option<gpui::AnyElement> {
        let (edit, _) = self.text_edit.as_ref()?;
        let focus = edit.read(cx).focus.clone();
        Some(
            div()
                .absolute()
                .size_0()
                .key_context(text_edit::CONTEXT)
                .track_focus(&focus)
                .on_action(window.listener_for(edit, TextEdit::backspace))
                .on_action(window.listener_for(edit, TextEdit::delete))
                .on_action(window.listener_for(edit, TextEdit::left))
                .on_action(window.listener_for(edit, TextEdit::right))
                .on_action(window.listener_for(edit, TextEdit::up))
                .on_action(window.listener_for(edit, TextEdit::down))
                .on_action(window.listener_for(edit, TextEdit::select_left))
                .on_action(window.listener_for(edit, TextEdit::select_right))
                .on_action(window.listener_for(edit, TextEdit::select_up))
                .on_action(window.listener_for(edit, TextEdit::select_down))
                .on_action(window.listener_for(edit, TextEdit::word_left))
                .on_action(window.listener_for(edit, TextEdit::word_right))
                .on_action(window.listener_for(edit, TextEdit::home))
                .on_action(window.listener_for(edit, TextEdit::end))
                .on_action(window.listener_for(edit, TextEdit::select_all))
                .on_action(window.listener_for(edit, TextEdit::copy))
                .on_action(window.listener_for(edit, TextEdit::cut))
                .on_action(window.listener_for(edit, TextEdit::paste))
                .on_action(window.listener_for(edit, TextEdit::newline))
                .on_action(window.listener_for(edit, TextEdit::exit))
                .on_action(window.listener_for(edit, TextEdit::toggle_bold))
                .on_action(window.listener_for(edit, TextEdit::toggle_italic))
                .on_action(window.listener_for(edit, TextEdit::toggle_underline))
                .on_action(window.listener_for(edit, TextEdit::toggle_strikethrough))
                .into_any_element(),
        )
    }

    // ---- Properties fields -------------------------------------------------------------

    /// Panel field bound to `key`, showing `value` (unless being edited).
    pub(crate) fn field(&mut self, key: &str, value: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextField> {
        let field = match self.fields.get(key) {
            Some(f) => f.clone(),
            None => {
                let f = cx.new(|cx| TextField::new(window, cx));
                let k = key.to_string();
                self.field_subs.push(cx.subscribe_in(&f, window, move |this, _, ev: &TextFieldEvent, window, cx| {
                    match ev {
                        TextFieldEvent::Changed(v) if k == "asset_search" => {
                            this.asset_query = v.clone();
                            cx.notify();
                            return;
                        }
                        TextFieldEvent::Changed(v) if k == crate::font_picker::SEARCH_KEY => {
                            this.font_query = v.clone();
                            cx.notify();
                            return;
                        }
                        TextFieldEvent::Changed(_) => return,
                        TextFieldEvent::Commit(_) if k == crate::font_picker::SEARCH_KEY => this.commit_font_search(cx),
                        TextFieldEvent::Cancel if k == crate::font_picker::SEARCH_KEY => this.open_menu = None,
                        // Focus went elsewhere: don't take it back.
                        TextFieldEvent::Blurred => {
                            if k == "rename" {
                                this.renaming = None;
                                cx.notify();
                            }
                            return;
                        }
                        TextFieldEvent::Commit(v) if k == "rename" => {
                            if let Some(id) = this.renaming.take() {
                                let name = v.trim();
                                if !name.is_empty() {
                                    this.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), "name": name}]}), cx);
                                }
                            }
                        }
                        TextFieldEvent::Cancel if k == "rename" => this.renaming = None,
                        TextFieldEvent::Commit(v) if k == "asset_search" => {
                            this.asset_query = v.clone();
                        }
                        TextFieldEvent::Commit(v) if k.starts_with("cprop:") => {
                            let name = k.trim_start_matches("cprop:").to_string();
                            let ids: Vec<String> = this.engine.borrow().selection().iter().map(|s| s.to_string()).collect();
                            let mut props = serde_json::Map::new();
                            props.insert(name, v.clone().into());
                            this.run(json!({"command": "set_component_properties", "ids": ids, "properties": props}), cx);
                        }
                        TextFieldEvent::Commit(v) => this.apply_field(&k, v.trim(), cx),
                        TextFieldEvent::Cancel => {}
                    }
                    match &this.text_edit {
                        Some((edit, _)) => {
                            let f = edit.read(cx).focus.clone();
                            window.focus(&f, cx);
                        }
                        None => window.focus(&this.focus, cx),
                    }
                }));
                self.fields.insert(key.to_string(), f.clone());
                f
            }
        };
        field.update(cx, |f, _| f.set_text(value, window));
        field
    }

    /// Applies a committed panel field to every selected layer.
    fn apply_field(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if key.starts_with("paint:") || key.starts_with("effect:") {
            return self.apply_style_field(key, value, cx);
        }
        if key.starts_with("grid:") {
            return self.apply_grid_field(key, value, cx);
        }
        if ["style:", "var:", "coll:", "mode:"].iter().any(|p| key.starts_with(p)) {
            return self.apply_asset_field(key, value, cx);
        }
        let nodes: Vec<(NodeId, NodeKind, fg_model::Props)> = {
            let e = self.engine.borrow();
            e.selection().iter().filter_map(|id| e.document().get(*id)).map(|n| (n.id, n.kind, n.props.clone())).collect()
        };
        if nodes.is_empty() {
            if key == "page_name" {
                let page = self.engine.borrow().current_page();
                // Pages are renamed through the same update path.
                self.run(json!({"command": "update_nodes", "updates": [{"id": page.to_string(), "name": value}]}), cx);
            }
            return;
        }
        let num = || value.trim_end_matches(['%', '°']).trim().replace(',', ".").parse::<f64>().ok();
        let mut updates = vec![];
        for (id, kind, _) in nodes {
            let mut u = json!({"id": id.to_string()});
            let prop = key;
            match prop {
                "name" | "font_family" => u[prop] = value.into(),
                "pad_h" | "pad_v" => match num() {
                    Some(v) => {
                        let (a, b) = if prop == "pad_h" { ("padding_left", "padding_right") } else { ("padding_top", "padding_bottom") };
                        u[a] = v.into();
                        u[b] = v.into();
                    }
                    None => return self.set_status(format!("'{value}' is not a number")),
                },
                "font_size" | "letter_spacing" => {
                    // Text style: goes to the selected characters while editing text.
                    if let Some(v) = num() {
                        let v = if prop == "font_size" { v.max(1.0) } else { v };
                        self.apply_text_style(json!({prop: v}), cx);
                    }
                    return;
                }
                "min_width" | "max_width" | "min_height" | "max_height" => {
                    u[prop] = if value.is_empty() || value == "–" || value == "-" || value.eq_ignore_ascii_case("none") {
                        Value::Null
                    } else {
                        match num() {
                            Some(v) if v >= 0.0 => v.into(),
                            _ => return self.set_status(format!("'{value}' is not a size")),
                        }
                    }
                }
                "x" | "y" | "rotation" | "stroke_weight" | "item_spacing" | "counter_axis_spacing" | "paragraph_indent" => match num() {
                    Some(v) => u[prop] = v.into(),
                    None => return self.set_status(format!("'{value}' is not a number")),
                },
                "paragraph_spacing" => match num() {
                    Some(v) if v >= 0.0 => u[prop] = v.into(),
                    _ => return self.set_status(format!("'{value}' is not a valid spacing")),
                },
                "corner_radius" | "top_left_radius" | "top_right_radius" | "bottom_right_radius" | "bottom_left_radius" => match num() {
                    Some(v) if v >= 0.0 => u[prop] = v.into(),
                    _ => return self.set_status(format!("'{value}' is not a valid radius")),
                },
                "width" | "height" => match num() {
                    Some(v) if v >= 0.0 => {
                        u[prop] = v.into();
                        if kind == NodeKind::Text {
                            u["text_auto_resize"] = if prop == "height" { "NONE".into() } else { "HEIGHT".into() };
                        }
                    }
                    _ => return self.set_status(format!("'{value}' is not a valid size")),
                },
                "opacity" => match num() {
                    Some(v) => u["opacity"] = (v / 100.0).clamp(0.0, 1.0).into(),
                    None => return self.set_status(format!("'{value}' is not a number")),
                },
                "dash" => {
                    let parts: Result<Vec<f64>, _> = value
                        .split([',', ' '])
                        .filter(|t| !t.is_empty())
                        .map(|t| t.parse::<f64>())
                        .collect();
                    u["dash_pattern"] = match parts {
                        _ if value.is_empty() || value.eq_ignore_ascii_case("solid") => json!([]),
                        Ok(v) if v.iter().all(|d| *d >= 0.0) => json!(v),
                        _ => return self.set_status(format!("'{value}' is not a dash pattern (e.g. 4, 4)")),
                    };
                }
                "font_weight" => match num() {
                    Some(v) => u["font_weight"] = (v.clamp(1.0, 1000.0) as u16).into(),
                    None => return self.set_status(format!("'{value}' is not a weight")),
                },
                "line_height" => {
                    // Text style: goes to the selected characters while editing text.
                    let v = if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                        Value::Null
                    } else {
                        match num() {
                            Some(v) if v > 0.0 => v.into(),
                            _ => return self.set_status(format!("'{value}' is not a line height")),
                        }
                    };
                    self.apply_text_style(json!({"line_height": v}), cx);
                    return;
                }
                _ => return,
            }
            updates.push(u);
        }
        self.run(json!({"command": "update_nodes", "updates": updates}), cx);
    }
}

/// Visible, in-flow children of an auto layout frame, excluding `moving`.
fn flow_siblings(doc: &Document, parent: NodeId, moving: &[NodeId]) -> Vec<NodeId> {
    doc.get(parent)
        .map(|n| n.children.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !moving.contains(c))
        .filter(|c| doc.get(*c).is_some_and(|n| n.props.visible && n.props.layout_positioning == fg_model::LayoutPositioning::Auto))
        .collect()
}

fn created_id(r: &Option<Value>) -> Option<NodeId> {
    r.as_ref()?["created"][0]["id"].as_str()?.parse().ok()
}

pub(crate) fn fmt(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string() }
}

/// New x/y/width/height when dragging `handle` of a layer (with props
/// `start` at drag start) to `m`, in parent coordinates. The opposite side
/// stays fixed, also for rotated layers. `keep_ratio` preserves proportions.
fn resize(start: &fg_model::Props, handle: Handle, m: KPoint, keep_ratio: bool) -> Value {
    let (w0, h0) = (start.width.max(0.0), start.height.max(0.0));
    let rot = Affine::rotate(start.rotation.to_radians());
    let t0 = Affine::translate((start.x, start.y)) * Affine::rotate_about(start.rotation.to_radians(), KPoint::new(w0 / 2.0, h0 / 2.0));
    let ml = t0.inverse() * m;
    let (hx, hy) = handle.pos();
    let mut w = if handle.moves_x() { if hx == 1.0 { ml.x } else { w0 - ml.x } } else { w0 };
    let mut h = if handle.moves_y() { if hy == 1.0 { ml.y } else { h0 - ml.y } } else { h0 };
    w = w.max(1.0).round();
    h = h.max(1.0).round();
    if keep_ratio && w0 > 0.0 && h0 > 0.0 {
        let s = if handle.moves_x() && handle.moves_y() { (w / w0).max(h / h0) } else if handle.moves_x() { w / w0 } else { h / h0 };
        w = (w0 * s).max(1.0).round();
        h = (h0 * s).max(1.0).round();
    }
    // Anchor: the opposite side, as fractions of the box.
    let fx = if handle.moves_x() { 1.0 - hx } else { 0.0 };
    let fy = if handle.moves_y() { 1.0 - hy } else { 0.0 };
    let anchor = t0 * KPoint::new(fx * w0, fy * h0);
    let c = Vec2::new(w / 2.0, h / 2.0);
    let a_rel = rot * (KPoint::new(fx * w, fy * h) - c.to_point()).to_point();
    let origin = anchor - c - a_rel.to_vec2();
    json!({"x": origin.x.round(), "y": origin.y.round(), "width": w, "height": h})
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = {
            let e = self.engine.borrow();
            e.document().get(e.current_page()).is_none_or(|p| p.children.is_empty())
        };
        if self.page_was_empty && !empty {
            self.needs_fit = true;
        }
        self.page_was_empty = empty;
        if self.needs_fit {
            self.fit();
            if self.needs_fit {
                self.wake_after(Duration::ZERO, cx); // canvas bounds known after first layout
            }
        }
        window.set_window_title(&format!("{} — Freegma", self.title()));
        let status = self.status.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(6)).map(|(m, _)| m.clone());
        let text_keys = self.text_edit_keys(window, cx);
        let layers = self.layers_panel(window, cx);
        let props = self.properties_panel(window, cx);
        let toolbar = self.toolbar(cx);
        let presence = self.presence_bar(cx);
        let variables = self.variables_modal(window, cx);
        let menu = self.render_context_menu(cx);
        if self.agents.values().any(|(_, w)| w.is_some_and(|w| w.elapsed() < AGENT_ACTIVE)) {
            self.wake_after(Duration::from_millis(500), cx); // so "working" turns off on time
        }

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| {
                if ev.keystroke.key == "space" {
                    this.space_down = false;
                    this.set_tool(this.tool);
                    cx.notify();
                }
            }))
            .size_full()
            .flex()
            .font_family(FONT)
            .text_size(px(11.))
            .bg(rgb(BG_PANEL))
            .child(layers)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .cursor(self.cursor)
                    .on_scroll(cx.listener(Self::on_scroll))
                    .on_pinch(cx.listener(Self::on_pinch))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                        let at = window.mouse_position();
                        let o = this.canvas_bounds.get().origin;
                        let (x, y) = this.camera.get().screen_to_page(f32::from(at.x - o.x) as f64, f32::from(at.y - o.y) as f64);
                        let svgs = this.read_svg_files(paths.paths());
                        if !svgs.is_empty() {
                            this.import_svgs(svgs, Some(KPoint::new(x, y)), cx);
                        }
                        let files: Vec<_> = paths.paths().iter().filter(|p| !crate::image_import::is_svg_path(p)).cloned().map(crate::image_import::ImageInput::File).collect();
                        if !files.is_empty() {
                            this.place_images(files, Some(KPoint::new(x, y)), cx);
                        }
                    }))
                    .on_drop(cx.listener(|this, drag: &crate::assets::AssetDrag, window, cx| {
                        let at = window.mouse_position();
                        this.drop_asset(drag, at, cx);
                    }))
                    .child(self.canvas_element(cx))
                    .children(text_keys)
                    .child(toolbar)
                    .children(presence)
                    .children(variables)
                    .when_some(status, |d, msg| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(12.))
                                .left(px(12.))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(4.))
                                .bg(rgb(BG_PANEL))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .text_color(rgb(TEXT))
                                .occlude()
                                .child(msg),
                        )
                    }),
            )
            .child(props)
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(x: f64, y: f64, w: f64, h: f64, rot: f64) -> fg_model::Props {
        fg_model::Props { x, y, width: w, height: h, rotation: rot, ..Default::default() }
    }

    fn corner(p: &fg_model::Props, fx: f64, fy: f64) -> KPoint {
        let t = Affine::translate((p.x, p.y)) * Affine::rotate_about(p.rotation.to_radians(), KPoint::new(p.width / 2.0, p.height / 2.0));
        t * KPoint::new(fx * p.width, fy * p.height)
    }

    fn apply(start: &fg_model::Props, v: &Value) -> fg_model::Props {
        props(v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap(), v["width"].as_f64().unwrap(), v["height"].as_f64().unwrap(), start.rotation)
    }

    #[test]
    fn resize_se_keeps_top_left() {
        let s = props(10.0, 20.0, 100.0, 50.0, 0.0);
        let v = resize(&s, Handle::SE, KPoint::new(150.0, 100.0), false);
        assert_eq!(v, json!({"x": 10.0, "y": 20.0, "width": 140.0, "height": 80.0}));
    }

    #[test]
    fn resize_nw_keeps_bottom_right() {
        let s = props(10.0, 20.0, 100.0, 50.0, 0.0);
        let v = resize(&s, Handle::NW, KPoint::new(0.0, 0.0), false);
        assert_eq!(v, json!({"x": 0.0, "y": 0.0, "width": 110.0, "height": 70.0}));
    }

    #[test]
    fn resize_rotated_keeps_opposite_corner_fixed() {
        let s = props(100.0, 100.0, 200.0, 100.0, 30.0);
        let fixed = corner(&s, 0.0, 0.0);
        let target = corner(&s, 1.0, 1.0) + Vec2::new(20.0, 10.0);
        let r = apply(&s, &resize(&s, Handle::SE, target, false));
        let after = corner(&r, 0.0, 0.0);
        assert!(fixed.distance(after) < 1.5, "{fixed:?} vs {after:?}");
        assert!(r.width > 200.0);
    }

    #[test]
    fn resize_edge_changes_one_dimension() {
        let s = props(0.0, 0.0, 100.0, 100.0, 0.0);
        let v = resize(&s, Handle::E, KPoint::new(160.0, 999.0), false);
        assert_eq!(v, json!({"x": 0.0, "y": 0.0, "width": 160.0, "height": 100.0}));
    }

    #[test]
    fn resize_with_ratio() {
        let s = props(0.0, 0.0, 100.0, 50.0, 0.0);
        let v = resize(&s, Handle::SE, KPoint::new(200.0, 60.0), true);
        assert_eq!(v, json!({"x": 0.0, "y": 0.0, "width": 200.0, "height": 100.0}));
    }
}

/// Top-level containers whose children are picked directly by a click.
fn see_through(n: &fg_model::Node) -> bool {
    matches!(n.kind, NodeKind::Frame | NodeKind::Component | NodeKind::ComponentSet)
}

/// Whether `siblings[index]` is clipped away at page point `p` by a mask
/// below it (the nearest visible `is_mask` sibling, as the renderer does).
fn masked_out(doc: &Document, siblings: &[NodeId], index: usize, p: KPoint) -> bool {
    let Some(mask) = siblings[..index].iter().rev().filter_map(|m| doc.get(*m)).find(|m| m.props.is_mask && m.props.visible) else {
        return false;
    };
    let local = doc.page_transform(mask.id).inverse() * p;
    let (path, rule) = fg_render::cpu::outline(doc, mask, 0.0);
    let w = fg_render::kurbo_winding(&path, (local.x, local.y));
    if rule == fg_render::Fill::EvenOdd { w % 2 == 0 } else { w == 0 }
}
