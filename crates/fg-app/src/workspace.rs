//! A window's root: a tab bar with the file browser (Home) and one tab per
//! open file, like Figma's desktop app. Every window shares the file library
//! and the live socket ([`Windows`], an app global); agents talk to the active
//! tab of the most recently focused window.

use crate::editor::{Editor, EditorEvent};
use crate::home::{Home, HomeEvent};
use crate::theme::*;
use fg_api::commands::Command;
use fg_api::live::LiveRequest;
use fg_api::Response;
use fg_library::Library;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, CursorStyle, Entity, FocusHandle, Global, KeyDownEvent, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Point, PromptLevel, SharedString, Subscription, WeakEntity, Window, WindowBounds, WindowOptions,
    anchored, deferred, div, prelude::*, px, rgb, size, svg,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const TAB_BAR: f32 = 36.0;
const BG_TABS: u32 = 0x1e1e1e;
const ICON_HOME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><path d="M2.5 7.2 8 2.8l5.5 4.4V13a.5.5 0 0 1-.5.5H9.6V10H6.4v3.5H3a.5.5 0 0 1-.5-.5Z"/></svg>"#;

/// What every window shares: the file library, the live socket and which
/// window agents talk to.
pub struct Windows {
    library: Rc<RefCell<Library>>,
    list: Vec<WeakEntity<Workspace>>,
    /// The most recently focused window (agents' commands go to its active tab).
    last_active: Option<WeakEntity<Workspace>>,
    /// A problem found at startup, shown by the first window.
    startup_status: Option<String>,
    _live: Option<crate::live::SocketGuard>,
}

impl Global for Windows {}

impl Windows {
    /// Opens the library and starts the live socket (once, before the first window).
    pub fn init(cx: &mut App) {
        let mut status = None;
        let library = match Library::open_default() {
            Ok(l) => l,
            Err(e) => {
                // Fall back to a library in the temp dir so the app still works.
                status = Some(format!("Couldn't open the file library: {e}"));
                Library::open(std::env::temp_dir().join("freegma-library")).expect("temp library")
            }
        };
        cx.set_global(Windows { library: Rc::new(RefCell::new(library)), list: vec![], last_active: None, startup_status: status, _live: None });
        match crate::live::start(cx) {
            Ok(guard) => cx.global_mut::<Windows>()._live = Some(guard),
            Err(e) => cx.global_mut::<Windows>().startup_status = Some(format!("Agents can't connect: {e}")),
        }
    }

    /// Open windows, oldest first.
    pub fn workspaces(cx: &App) -> Vec<Entity<Workspace>> {
        cx.try_global::<Windows>().map_or_else(Vec::new, |w| w.list.iter().filter_map(WeakEntity::upgrade).collect())
    }

    /// The window agents talk to.
    pub fn target(cx: &App) -> Option<Entity<Workspace>> {
        let w = cx.try_global::<Windows>()?;
        w.last_active.as_ref().and_then(WeakEntity::upgrade).or_else(|| w.list.iter().rev().find_map(WeakEntity::upgrade))
    }
}

/// What a new window starts with.
pub enum WindowInit {
    /// The file browser, plus this file in a tab (created if it doesn't exist).
    Home(Option<PathBuf>),
    /// A tab moved from another window.
    Editor(Entity<Editor>),
}

/// Opens a window (cascaded from the others where the platform lets us place it).
pub fn open_window(init: WindowInit, cx: &mut App) {
    let n = cx.windows().len();
    let mut bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    let step = px(28. * (n % 8) as f32);
    bounds.origin.x += step;
    bounds.origin.y += step;
    let r = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| {
        let view = cx.new(|cx| Workspace::new(init, window, cx));
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| v.update(cx, |w, cx| w.should_close(window, cx)));
        view
    });
    if let Err(e) = r {
        eprintln!("couldn't open a window: {e}");
    }
}

/// New position of the tab at `active` after moving the tab at `from` to `to`.
fn moved_index(active: usize, from: usize, to: usize) -> usize {
    if active == from {
        to
    } else if from < active && active <= to {
        active - 1
    } else if to <= active && active < from {
        active + 1
    } else {
        active
    }
}

struct Tab {
    editor: Entity<Editor>,
    _sub: Subscription,
}

/// A tab being dragged in the tab bar.
#[derive(Clone)]
struct TabDrag {
    from: usize,
    name: SharedString,
}

struct TabPreview(SharedString);

impl gpui::Render for TabPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(12.)).py(px(6.)).rounded(px(4.)).bg(rgb(BG_PANEL)).border_1().border_color(rgb(ACCENT)).text_color(rgb(TEXT)).text_size(px(12.)).font_family(FONT).child(self.0.clone())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum TabCmd {
    Close,
    CloseOthers,
    MoveToNewWindow,
}

pub struct Workspace {
    library: Rc<RefCell<Library>>,
    home: Entity<Home>,
    tabs: Vec<Tab>,
    /// Index in `tabs`; None = the file browser.
    active: Option<usize>,
    /// Focus the active view on the next render (we may not have a window when switching).
    needs_focus: bool,
    status: Option<(String, Instant)>,
    window: AnyWindowHandle,
    /// Right-click menu of a tab: where, and which tab.
    tab_menu: Option<(Point<Pixels>, usize)>,
    _home_sub: Subscription,
    _activation: Subscription,
}

/// Same file? (paths compared after resolving links and `..`).
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

impl Workspace {
    pub fn new(init: WindowInit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (library, status) = {
            let g = cx.global_mut::<Windows>();
            (g.library.clone(), g.startup_status.take())
        };
        let home = cx.new(|cx| Home::new(library.clone(), cx));
        let home_sub = cx.subscribe(&home, |this, _, ev: &HomeEvent, cx| match ev {
            HomeEvent::Open { path, new_tab } => this.open_file(path.clone(), *new_tab, cx),
            HomeEvent::OpenDialog => this.open_dialog(cx),
            HomeEvent::OpenInWindow(path) => this.open_in_new_window(path.clone(), cx),
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                cx.global_mut::<Windows>().last_active = Some(cx.entity().downgrade());
                // Another window may have changed the library.
                if this.active.is_none() {
                    this.home.update(cx, |h, cx| h.refresh(cx));
                }
            }
        });
        let me_weak = cx.entity().downgrade();
        let g = cx.global_mut::<Windows>();
        g.list.retain(|w| w.upgrade().is_some());
        g.list.push(me_weak.clone());
        g.last_active = Some(me_weak);
        let mut me = Self {
            library,
            home,
            tabs: vec![],
            active: None,
            needs_focus: true,
            status: status.map(|s| (s, Instant::now())),
            window: window.window_handle(),
            tab_menu: None,
            _home_sub: home_sub,
            _activation: activation,
        };
        match init {
            WindowInit::Home(Some(p)) if p.exists() => me.open_file(p, true, cx),
            WindowInit::Home(Some(p)) => {
                // `freegma new.fgm`: start that file.
                match fg_api::save_document(&fg_model::Document::new(1), &p) {
                    Ok(()) => me.open_file(p, true, cx),
                    Err(e) => me.set_status(format!("Couldn't create {}: {e}", p.display())),
                }
            }
            WindowInit::Home(None) => {}
            WindowInit::Editor(editor) => me.add_tab(editor, cx),
        }
        me
    }

    fn set_status(&mut self, msg: String) {
        self.status = Some((msg, Instant::now()));
    }

    fn active_editor(&self) -> Option<&Entity<Editor>> {
        self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.editor)
    }

    fn activate(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.active = index.filter(|i| *i < self.tabs.len());
        if self.active.is_none() {
            self.home.update(cx, |h, cx| h.refresh(cx));
        }
        self.needs_focus = true;
        cx.notify();
    }

    fn tab_for(&self, path: &Path, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|t| t.editor.read(cx).path.as_deref().is_some_and(|p| same_file(p, path)))
    }

    /// If another window has `path` open, brings that window and tab to the front.
    fn focus_elsewhere(&self, path: &Path, cx: &mut Context<Self>) -> bool {
        let me = cx.entity();
        for ws in Windows::workspaces(cx).into_iter().filter(|w| *w != me) {
            let Some(i) = ws.read(cx).tab_for(path, cx) else { continue };
            let handle = ws.read(cx).window;
            ws.update(cx, |w, cx| w.activate(Some(i), cx));
            handle.update(cx, |_, window, _| window.activate_window()).ok();
            return true;
        }
        false
    }

    /// Opens `path` in a tab (or switches to the tab, in any window, that has it).
    pub fn open_file(&mut self, path: PathBuf, _new_tab: bool, cx: &mut Context<Self>) {
        if let Some(i) = self.tab_for(&path, cx) {
            return self.activate(Some(i), cx);
        }
        if self.focus_elsewhere(&path, cx) {
            return;
        }
        let check = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| fg_model::Document::from_bytes(&b, 1).map(|_| ()).map_err(|e| e.to_string()));
        if let Err(e) = check {
            self.library.borrow_mut().forget_recent(&path).ok();
            self.set_status(format!("Couldn't open {}: {e}", path.display()));
            self.home.update(cx, |h, cx| h.refresh(cx));
            return cx.notify();
        }
        let autosave = self.library.borrow().contains(&path);
        let editor = cx.new(|cx| {
            let mut e = Editor::new(Some(path.clone()), cx);
            e.autosave = autosave;
            e.remember_file(&path);
            e.recover_if_pending(cx);
            e.start_recovery_timer(cx);
            e
        });
        self.add_tab(editor, cx);
    }

    fn add_tab(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&editor, Self::on_editor_event);
        self.tabs.push(Tab { editor, _sub: sub });
        self.activate(Some(self.tabs.len() - 1), cx);
    }

    /// "Open in new window" (or the window that already has it).
    pub fn open_in_new_window(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(i) = self.tab_for(&path, cx) {
            return self.detach_tab(i, cx);
        }
        if !self.focus_elsewhere(&path, cx) {
            cx.defer(move |cx| open_window(WindowInit::Home(Some(path)), cx));
        }
    }

    /// Moves a tab (with its undo history, selection and camera) to a new window.
    fn detach_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs.get(i).map(|t| t.editor.clone()) else { return };
        self.remove_tab(i, cx);
        cx.defer(move |cx| open_window(WindowInit::Editor(editor), cx));
    }

    /// Drag and drop in the tab bar: the tab at `from` goes to position `to`.
    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        if from >= n || from == to {
            return;
        }
        let to = to.min(n - 1);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.active.map(|a| moved_index(a, from, to));
        cx.notify();
    }

    fn run_tab_cmd(&mut self, cmd: TabCmd, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        match cmd {
            TabCmd::Close => self.request_close(i, window, cx),
            TabCmd::CloseOthers => {
                // Closing reorders the list, so ask by editor rather than index.
                let others: Vec<_> = self.tabs.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, t)| t.editor.clone()).collect();
                for e in others {
                    e.update(cx, |e, cx| e.close_tab(window, cx));
                }
            }
            TabCmd::MoveToNewWindow => self.detach_tab(i, cx),
        }
        cx.notify();
    }

    /// A new file in Drafts, opened in a tab.
    pub fn new_file(&mut self, cx: &mut Context<Self>) {
        let drafts = self.library.borrow().drafts_dir();
        let r = self.library.borrow_mut().create_file(&drafts, None);
        match r {
            Ok(p) => self.open_file(p, true, cx),
            Err(e) => {
                self.set_status(format!("Couldn't create a file: {e}"));
                cx.notify();
            }
        }
    }

    pub fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |w, cx| {
                for p in paths {
                    w.open_file(p, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn tab_index(&self, editor: &Entity<Editor>) -> Option<usize> {
        self.tabs.iter().position(|t| t.editor == *editor)
    }

    fn remove_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        self.tabs.remove(i);
        let next = match self.active {
            Some(a) if a == i => (!self.tabs.is_empty()).then(|| i.saturating_sub(1).min(self.tabs.len() - 1)),
            Some(a) if a > i => Some(a - 1),
            other => other,
        };
        self.activate(next, cx);
    }

    /// Close button / middle click: the editor saves or asks first.
    fn request_close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.get(i) {
            t.editor.clone().update(cx, |e, cx| e.close_tab(window, cx));
        }
    }

    fn switch(&mut self, step: isize, cx: &mut Context<Self>) {
        // Home is position 0, tabs follow.
        let n = self.tabs.len() as isize + 1;
        let cur = self.active.map_or(0, |i| i as isize + 1);
        let next = (cur + step).rem_euclid(n);
        self.activate(if next == 0 { None } else { Some(next as usize - 1) }, cx);
    }

    fn on_editor_event(&mut self, editor: Entity<Editor>, ev: &EditorEvent, cx: &mut Context<Self>) {
        match ev {
            EditorEvent::Open { path, new_tab } => self.open_file(path.clone(), *new_tab, cx),
            EditorEvent::NewFile => self.new_file(cx),
            EditorEvent::OpenDialog => self.open_dialog(cx),
            EditorEvent::CloseTab => {
                if let Some(i) = self.tab_index(&editor) {
                    self.remove_tab(i, cx);
                }
            }
            EditorEvent::SwitchTab(step) => self.switch(*step, cx),
            EditorEvent::GoHome => self.activate(None, cx),
            EditorEvent::NewWindow => cx.defer(|cx| open_window(WindowInit::Home(None), cx)),
            EditorEvent::Saved { path, doc } => {
                // Thumbnail for the file browser, rendered off the UI thread.
                let root = self.library.borrow().root().to_path_buf();
                let (path, doc) = (path.clone(), doc.clone());
                let task = cx.background_spawn(async move { Library::open(root).and_then(|l| l.write_thumbnail(&path, &doc)) });
                cx.spawn(async move |this, cx| {
                    task.await.ok();
                    this.update(cx, |w, cx| w.home.update(cx, |h, cx| h.refresh(cx))).ok();
                })
                .detach();
                cx.notify();
            }
        }
    }

    /// Window close: library files save themselves; others ask once for all.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut unsaved = vec![];
        for t in &self.tabs {
            t.editor.update(cx, |e, cx| {
                if e.is_dirty() {
                    match e.path.clone() {
                        Some(p) if e.autosave => {
                            e.write_to(&p, cx);
                        }
                        _ => unsaved.push(cx.entity()),
                    }
                }
            });
        }
        if unsaved.is_empty() {
            return true;
        }
        let msg = if unsaved.len() == 1 { "Save changes before closing?".to_string() } else { format!("{} files have unsaved changes. Save them?", unsaved.len()) };
        let rx = window.prompt(PromptLevel::Warning, &msg, Some("Your changes will be lost if you don't save them."), &["Save", "Don't Save", "Cancel"], cx);
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            cx.update(|cx| {
                match answer {
                    0 => {
                        for e in &unsaved {
                            let ok = e.update(cx, |e, cx| e.path.clone().is_some_and(|p| e.write_to(&p, cx)));
                            if !ok {
                                return; // untitled or failed: keep the window open
                            }
                        }
                    }
                    1 => {
                        for e in &unsaved {
                            e.update(cx, |e, _| e.drop_recovery());
                        }
                    }
                    _ => return,
                }
                // Don't ask again when the window closes.
                this.update(cx, |w, _| w.tabs.clear()).ok();
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        })
        .detach();
        false
    }

    /// A command from an agent (live socket).
    pub fn execute_remote(&mut self, req: LiveRequest, cx: &mut Context<Self>) -> Result<Response, String> {
        if let Command::OpenFile(p) = &req.command {
            let Some(path) = p.path.clone().map(PathBuf::from) else {
                let current = self.active_editor().and_then(|e| e.read(cx).path.clone());
                let tabs: Vec<String> = self.tabs.iter().filter_map(|t| t.editor.read(cx).path.as_ref().map(|p| p.display().to_string())).collect();
                return Ok(Response::Json(serde_json::json!({"path": current.map(|p| p.display().to_string()), "open_tabs": tabs})));
            };
            if !path.is_file() {
                return Err(format!("{} doesn't exist (create it with the files tool)", path.display()));
            }
            self.open_file(path.clone(), true, cx);
            return match self.active_editor() {
                Some(e) if e.read(cx).path.as_deref().is_some_and(|p| same_file(p, &path)) => Ok(Response::Json(serde_json::json!({"opened": path.display().to_string()}))),
                _ => Err(self.status.as_ref().map_or_else(|| "couldn't open the file".into(), |s| s.0.clone())),
            };
        }
        let Some(editor) = self.active_editor().cloned() else {
            return Err("No file is open in Freegma (the file browser is showing). Open one with the files tool: \
                {\"action\": \"open\", \"path\": …} (list them with {\"action\": \"list\"})."
                .into());
        };
        editor.update(cx, |e, cx| e.execute_remote(req, cx))
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // With a file open, its editor handles keys (and emits tab events).
        if self.active.is_some() {
            return;
        }
        let m = &ev.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        match ev.keystroke.key.as_str() {
            "tab" if ctrl => self.switch(if m.shift { -1 } else { 1 }, cx),
            "o" if ctrl => self.open_dialog(cx),
            "n" if ctrl && m.shift => cx.defer(|cx| open_window(WindowInit::Home(None), cx)),
            _ => {}
        }
    }

    fn tab_bar(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let home_active = self.active.is_none();
        let home = div()
            .id("tab-home")
            .flex()
            .items_center()
            .justify_center()
            .w(px(44.))
            .h_full()
            .when(home_active, |d| d.bg(rgb(BG_PANEL)))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(svg().size(px(16.)).path(SharedString::from("")).data(ICON_HOME.as_bytes()).text_color(rgb(if home_active { TEXT } else { TEXT_MUTED })))
            .on_click(cx.listener(|this, _, _, cx| this.activate(None, cx)));
        let mut bar = div().flex().items_center().h(px(TAB_BAR)).flex_none().bg(rgb(BG_TABS)).border_b_1().border_color(rgb(BORDER)).child(home);
        for (i, t) in self.tabs.iter().enumerate() {
            let e = t.editor.read(cx);
            let name = e.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".to_string(), |s| s.to_string_lossy().to_string());
            let unsaved = e.is_dirty() && !e.autosave;
            let active = self.active == Some(i);
            let drag_name: SharedString = name.clone().into();
            let close = div()
                .id(SharedString::from(format!("tab-close-{i}")))
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded(px(3.))
                .text_color(rgb(TEXT_MUTED))
                .hover(|s| s.bg(rgb(BG_HOVER)).text_color(rgb(TEXT)))
                .child(if unsaved { "•" } else { "×" })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.request_close(i, window, cx);
                }));
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h_full()
                    .pl(px(12.))
                    .pr(px(6.))
                    .min_w(px(120.))
                    .max_w(px(220.))
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .cursor(CursorStyle::PointingHand)
                    .when(active, |d| d.bg(rgb(BG_PANEL)))
                    .when(!active, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(if active { TEXT } else { TEXT_MUTED })).child(name))
                    .child(close)
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(Some(i), cx)))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.request_close(i, window, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.tab_menu = Some((ev.position, i));
                        cx.notify();
                    }))
                    .on_drag(TabDrag { from: i, name: drag_name }, |d, _, _, cx| cx.new(|_| TabPreview(d.name.clone())))
                    .drag_over::<TabDrag>(|s, _, _, _| s.bg(rgb(BG_HOVER)).border_l_2().border_color(rgb(ACCENT)))
                    .on_drop(cx.listener(move |this, d: &TabDrag, _, cx| this.move_tab(d.from, i, cx))),
            );
        }
        let new = div()
            .id("tab-new")
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .ml(px(4.))
            .rounded(px(4.))
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(BG_HOVER)).text_color(rgb(TEXT)))
            .child("+")
            .on_click(cx.listener(|this, _, _, cx| this.new_file(cx)));
        // Dropping on the empty part of the bar moves the tab to the end.
        let last = self.tabs.len().saturating_sub(1);
        let rest = div()
            .id("tab-bar-rest")
            .flex_1()
            .h_full()
            .drag_over::<TabDrag>(|s, _, _, _| s.bg(rgb(BG_HOVER)))
            .on_drop(cx.listener(move |this, d: &TabDrag, _, cx| this.move_tab(d.from, last, cx)));
        bar.child(new).child(rest)
    }

    fn render_tab_menu(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (at, i) = self.tab_menu?;
        if i >= self.tabs.len() {
            return None;
        }
        let mut items = vec![("Close tab", TabCmd::Close)];
        if self.tabs.len() > 1 {
            items.push(("Close other tabs", TabCmd::CloseOthers));
        }
        items.push(("Move to new window", TabCmd::MoveToNewWindow));
        let mut list = div()
            .id("tab-menu")
            .occlude()
            .flex()
            .flex_col()
            .py(px(4.))
            .min_w(px(180.))
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(11.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.tab_menu = None;
                cx.notify();
            }));
        for (label, cmd) in items {
            list = list.child(
                div()
                    .id(SharedString::from(format!("tm-{label}")))
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .px(px(12.))
                    .text_color(rgb(TEXT))
                    .hover(|s| s.bg(rgb(ACCENT)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| this.run_tab_cmd(cmd, i, window, cx))),
            );
        }
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(list)).with_priority(2).into_any_element())
    }
}

impl gpui::Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_focus {
            self.needs_focus = false;
            let focus: FocusHandle = match self.active_editor() {
                Some(e) => e.read(cx).focus_handle().clone(),
                None => self.home.read(cx).focus_handle().clone(),
            };
            window.focus(&focus, cx);
        }
        if self.active.is_none() {
            window.set_window_title("Freegma");
        }
        let content: gpui::AnyView = match self.active_editor() {
            Some(e) => e.clone().into(),
            None => self.home.clone().into(),
        };
        let status = self.status.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(6)).map(|(m, _)| m.clone());
        let tabs = self.tab_bar(cx);
        let menu = self.render_tab_menu(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG_PANEL))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .font_family(FONT)
            .on_key_down(cx.listener(Self::on_key))
            .child(tabs)
            .child(div().flex_1().min_h_0().child(content))
            .children(status.map(|s| div().absolute().bottom(px(12.)).left(px(12.)).px(px(10.)).py(px(6.)).rounded(px(4.)).bg(rgb(BG_FIELD)).child(s)))
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_tab_keeps_the_active_one() {
        // Tabs A B C D, moving with remove + insert.
        let order = |from: usize, to: usize| {
            let mut v = vec!['A', 'B', 'C', 'D'];
            let t = v.remove(from);
            v.insert(to, t);
            v
        };
        for from in 0..4 {
            for to in 0..4 {
                let after = order(from, to);
                for active in 0..4 {
                    let tab = ['A', 'B', 'C', 'D'][active];
                    assert_eq!(after[moved_index(active, from, to)], tab, "from {from} to {to} active {active}");
                }
            }
        }
    }

    #[test]
    fn same_file_resolves_paths() {
        let dir = std::env::temp_dir();
        assert!(same_file(&dir.join("x.fgm"), &dir.join("x.fgm")));
        assert!(same_file(&dir, &dir.join("sub/..")) || !dir.join("sub").exists());
        assert!(!same_file(&dir.join("a.fgm"), &dir.join("b.fgm")));
    }
}
