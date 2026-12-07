//! The Home screen: the local file browser (recents, drafts, projects, trash,
//! search) backed by `fg-library`. The workspace shows it in a tab and reacts
//! to [`HomeEvent`]. Decisions (what a view lists, menus, labels) are pure
//! functions at the top so they can be tested; rendering is straightforward.
// Home is not wired into main yet (the workspace does that), so the public
// surface carries `allow(dead_code)`; remove them when it is used.

use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::*;
use crate::tools::*;
use crate::widgets::{icon_button, svg_button};
use fg_library::{FileEntry, Library, Location, Project, Sort, TrashItem, TrashKind, ago};
use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ObjectFit, Pixels, Point, PromptLevel, SharedString, StyledImage, Subscription, Window, anchored, deferred, div, img,
    prelude::*, px, rgb, svg,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[allow(dead_code)]
pub enum HomeEvent {
    /// Open a document (new_tab: Ctrl/middle click or "Open in new tab"; otherwise the workspace
    /// reuses an existing tab for that path or opens one).
    Open { path: PathBuf, new_tab: bool },
    /// "Open…" button: the workspace shows the system dialog and opens the file.
    OpenDialog,
    /// "Open in new window".
    OpenInWindow(PathBuf),
}

// ---- Pure logic ------------------------------------------------------------------

/// What the content area shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum View {
    Recents,
    Drafts,
    AllProjects,
    Trash,
    Project(String),
    Search(String),
}

impl View {
    pub(crate) fn title(&self) -> String {
        match self {
            View::Recents => "Recents".into(),
            View::Drafts => "Drafts".into(),
            View::AllProjects => "All projects".into(),
            View::Trash => "Trash".into(),
            View::Project(n) => n.clone(),
            View::Search(_) => "Search results".into(),
        }
    }

    /// Whether file cards also say where the file lives.
    pub(crate) fn shows_location(&self) -> bool {
        matches!(self, View::Recents | View::Search(_))
    }

    /// Whether the sort dropdown applies.
    pub(crate) fn sortable(&self) -> bool {
        !matches!(self, View::Trash)
    }

    /// Title and hint of the empty state.
    pub(crate) fn empty_text(&self) -> (&'static str, &'static str) {
        match self {
            View::Recents => ("No recent files", "Files you open show up here. Create a design file to get started."),
            View::Drafts => ("No drafts yet", "Files that are not in a project live here."),
            View::AllProjects => ("No projects yet", "Create a project with the + next to Projects, or link a folder from your disk."),
            View::Trash => ("The trash is empty", "Deleted files and projects can be restored from here."),
            View::Project(_) => ("This project is empty", "Create a design file to add it to this project."),
            View::Search(_) => ("No files match your search", "Try a different name or project."),
        }
    }
}

pub(crate) const SORTS: [Sort; 3] = [Sort::Modified, Sort::Name, Sort::Created];

pub(crate) fn sort_label(sort: Sort, view: &View) -> &'static str {
    match (sort, view) {
        (Sort::Modified, View::Recents) => "Last opened",
        (Sort::Modified, _) => "Last modified",
        (Sort::Name, _) => "Name",
        (Sort::Created, _) => "Date created",
    }
}

pub(crate) enum Content {
    Files(Vec<FileEntry>),
    Projects(Vec<Project>),
    Trash(Vec<TrashItem>),
}

impl Content {
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Content::Files(v) => v.is_empty(),
            Content::Projects(v) => v.is_empty(),
            Content::Trash(v) => v.is_empty(),
        }
    }
}

/// What `view` lists, sorted. Recents keep their "last opened" order unless
/// another sort is chosen.
pub(crate) fn load(lib: &Library, view: &View, sort: Sort) -> Content {
    match view {
        View::Recents => {
            let mut v = lib.recents();
            match sort {
                Sort::Modified => {}
                Sort::Name => v.sort_by_key(|f| f.name.to_lowercase()),
                Sort::Created => v.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.name.cmp(&b.name))),
            }
            Content::Files(v)
        }
        View::Drafts => Content::Files(lib.drafts(sort)),
        View::Project(name) => Content::Files(lib.project_files(name, sort).unwrap_or_default()),
        View::Search(q) => Content::Files(lib.search(q, sort)),
        View::AllProjects => {
            let mut v = lib.projects();
            match sort {
                Sort::Name => v.sort_by_key(|p| p.name.to_lowercase()),
                Sort::Modified | Sort::Created => v.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name))),
            }
            Content::Projects(v)
        }
        View::Trash => Content::Trash(lib.trash().to_vec()),
    }
}

/// Folder where a new or imported file goes: the open project, else Drafts.
pub(crate) fn target_dir(lib: &Library, view: &View) -> PathBuf {
    match view {
        View::Project(name) => lib.project_dir(name).unwrap_or_else(|_| lib.drafts_dir()),
        _ => lib.drafts_dir(),
    }
}

/// A trimmed, safe name or the reason it is not valid.
pub(crate) fn validate_name(name: &str) -> Result<String, String> {
    fg_library::clean_name(name).map_err(|e| e.to_string())
}

/// "Edited 3 days ago", plus " · <location>" where it helps.
pub(crate) fn file_subtitle(f: &FileEntry, view: &View) -> String {
    let recents = matches!(view, View::Recents);
    let when = if recents { f.opened.unwrap_or(f.modified) } else { f.modified };
    let verb = if recents && f.opened.is_some() { "Opened" } else { "Edited" };
    let base = format!("{verb} {}", ago(when));
    if view.shows_location() { format!("{base} · {}", f.location.label()) } else { base }
}

pub(crate) fn project_subtitle(p: &Project) -> String {
    format!("{} file{} · Edited {}", p.files, if p.files == 1 { "" } else { "s" }, ago(p.modified))
}

/// Where a trashed item was.
pub(crate) fn trash_origin(t: &TrashItem) -> String {
    let parent = t.original.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    parent.unwrap_or_else(|| "Library".into())
}

pub(crate) fn is_linked(p: &Project) -> bool {
    matches!(p.location, Location::Linked(_))
}

/// Everything a menu entry can do.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cmd {
    Open { path: PathBuf, new_tab: bool },
    OpenInWindow(PathBuf),
    Rename(PathBuf),
    Duplicate(PathBuf),
    MoveTo { path: PathBuf, dir: PathBuf },
    Star { path: PathBuf, on: bool },
    Reveal(PathBuf),
    Trash(PathBuf),
    OpenProject(String),
    RenameProject(String),
    DeleteProject { name: String, linked: bool },
    Restore(String),
    DeleteForever(String),
    EmptyTrash,
    SetSort(Sort),
    /// Pick a folder on disk and show it as a project.
    LinkFolder,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MenuItem {
    Item { label: String, cmd: Cmd, checked: bool },
    Sep,
}

fn item(label: impl Into<String>, cmd: Cmd) -> MenuItem {
    MenuItem::Item { label: label.into(), cmd, checked: false }
}

/// Right-click menu of a file.
pub(crate) fn file_menu(f: &FileEntry, projects: &[Project], drafts: &Path) -> Vec<MenuItem> {
    let p = f.path.clone();
    let mut v = vec![
        item("Open", Cmd::Open { path: p.clone(), new_tab: false }),
        item("Open in new tab", Cmd::Open { path: p.clone(), new_tab: true }),
        item("Open in new window", Cmd::OpenInWindow(p.clone())),
        MenuItem::Sep,
        item("Rename", Cmd::Rename(p.clone())),
        item("Duplicate", Cmd::Duplicate(p.clone())),
    ];
    let here = p.parent();
    if here != Some(drafts) {
        v.push(item("Move to Drafts", Cmd::MoveTo { path: p.clone(), dir: drafts.to_path_buf() }));
    }
    for pr in projects.iter().filter(|pr| here != Some(pr.path.as_path())) {
        v.push(item(format!("Move to {}", pr.name), Cmd::MoveTo { path: p.clone(), dir: pr.path.clone() }));
    }
    v.push(MenuItem::Sep);
    v.push(item(if f.starred { "Remove from starred" } else { "Add to starred" }, Cmd::Star { path: p.clone(), on: !f.starred }));
    v.push(item("Show in folder", Cmd::Reveal(p.clone())));
    v.push(MenuItem::Sep);
    v.push(item("Move to trash", Cmd::Trash(p)));
    v
}

/// Right-click menu of a project (library project or linked folder).
pub(crate) fn project_menu(p: &Project) -> Vec<MenuItem> {
    let mut v = vec![item("Open", Cmd::OpenProject(p.name.clone()))];
    if !is_linked(p) {
        v.push(item("Rename", Cmd::RenameProject(p.name.clone())));
    }
    v.push(item(if p.starred { "Remove from starred" } else { "Add to starred" }, Cmd::Star { path: p.path.clone(), on: !p.starred }));
    v.push(item("Show in folder", Cmd::Reveal(p.path.clone())));
    v.push(MenuItem::Sep);
    let linked = is_linked(p);
    v.push(item(if linked { "Remove linked folder" } else { "Delete project" }, Cmd::DeleteProject { name: p.name.clone(), linked }));
    v
}

pub(crate) fn sort_menu(current: Sort, view: &View) -> Vec<MenuItem> {
    SORTS.iter().map(|&s| MenuItem::Item { label: sort_label(s, view).into(), cmd: Cmd::SetSort(s), checked: s == current }).collect()
}

// ---- State -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum RenameTarget {
    File(PathBuf),
    Project(String),
}

#[derive(Clone)]
struct FileDrag {
    path: PathBuf,
    label: SharedString,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(4.)).rounded(px(4.)).bg(rgb(BG_PANEL)).border_1().border_color(rgb(ACCENT)).text_color(rgb(TEXT)).text_size(px(12.)).child(self.0.clone())
    }
}

type Thumb = (PathBuf, u64);

#[allow(dead_code)]
pub struct Home {
    library: Rc<RefCell<Library>>,
    focus: FocusHandle,
    view: View,
    sort: Sort,
    grid: bool,
    content: Content,
    projects: Vec<Project>,
    starred: (Vec<FileEntry>, Vec<Project>),
    selected: Option<PathBuf>,
    thumbs: HashMap<Thumb, Option<PathBuf>>,
    pending: HashSet<Thumb>,
    search: Option<(Entity<TextField>, Subscription)>,
    prev_view: View,
    rename: Option<(RenameTarget, Entity<TextField>, Subscription)>,
    new_project: Option<(Entity<TextField>, Subscription)>,
    menu: Option<(Point<Pixels>, Vec<MenuItem>)>,
    status: Option<String>,
    status_gen: u64,
}

impl EventEmitter<HomeEvent> for Home {}

#[allow(dead_code)]
impl Home {
    pub fn new(library: Rc<RefCell<Library>>, cx: &mut Context<Self>) -> Self {
        let mut h = Self {
            library,
            focus: cx.focus_handle(),
            view: View::Recents,
            sort: Sort::Modified,
            grid: true,
            content: Content::Files(vec![]),
            projects: vec![],
            starred: (vec![], vec![]),
            selected: None,
            thumbs: HashMap::new(),
            pending: HashSet::new(),
            search: None,
            prev_view: View::Recents,
            rename: None,
            new_project: None,
            menu: None,
            status: None,
            status_gen: 0,
        };
        h.refresh(cx);
        h
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Re-reads the library (call when shown again, or after files were saved).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        {
            let mut lib = self.library.borrow_mut();
            lib.reload();
            if let View::Project(n) = &self.view
                && lib.project_dir(n).is_err()
            {
                self.view = View::AllProjects;
            }
            self.content = load(&lib, &self.view, self.sort);
            self.projects = lib.projects();
            self.starred = lib.starred();
        }
        if let Some(sel) = &self.selected
            && !matches!(&self.content, Content::Files(v) if v.iter().any(|f| &f.path == sel))
        {
            self.selected = None;
        }
        self.request_thumbs(cx);
        cx.notify();
    }

    fn go(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.selected = None;
        self.rename = None;
        self.menu = None;
        if !matches!(self.view, View::Search(_)) {
            self.search = None;
        }
        self.refresh(cx);
    }

    fn set_status(&mut self, msg: String, cx: &mut Context<Self>) {
        self.status = Some(msg);
        self.status_gen += 1;
        let gen_ = self.status_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            this.update(cx, |h, cx| {
                if h.status_gen == gen_ {
                    h.status = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Runs a library change; shows the error if it fails. Always refreshes.
    fn apply<T, E: std::fmt::Display>(&mut self, f: impl FnOnce(&mut Library) -> Result<T, E>, cx: &mut Context<Self>) -> Option<T> {
        let r = f(&mut self.library.borrow_mut());
        let out = match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.set_status(e.to_string(), cx);
                None
            }
        };
        self.refresh(cx);
        out
    }

    fn request_thumbs(&mut self, cx: &mut Context<Self>) {
        let Content::Files(files) = &self.content else { return };
        let mut todo = vec![];
        {
            let lib = self.library.borrow();
            for f in files {
                let key = (f.path.clone(), f.modified);
                if self.thumbs.contains_key(&key) || self.pending.contains(&key) {
                    continue;
                }
                if let Some(t) = lib.cached_thumbnail(&f.path) {
                    self.thumbs.insert(key, Some(t));
                } else {
                    self.pending.insert(key.clone());
                    todo.push(key);
                }
            }
        }
        if todo.is_empty() {
            return;
        }
        let root = self.library.borrow().root().to_path_buf();
        cx.spawn(async move |this, cx| {
            for key in todo {
                let (root, path) = (root.clone(), key.0.clone());
                let r = cx.background_spawn(async move { Library::open(root).and_then(|l| l.thumbnail(&path)).ok() }).await;
                this.update(cx, |h, cx| {
                    h.pending.remove(&key);
                    h.thumbs.insert(key, r);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn selected_entry(&self) -> Option<&FileEntry> {
        let sel = self.selected.as_ref()?;
        match &self.content {
            Content::Files(v) => v.iter().find(|f| &f.path == sel),
            _ => None,
        }
    }

    fn new_file(&mut self, cx: &mut Context<Self>) {
        let dir = target_dir(&self.library.borrow(), &self.view);
        if let Some(path) = self.apply(|l| l.create_file(&dir, None), cx) {
            cx.emit(HomeEvent::Open { path, new_tab: true });
        }
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let dir = target_dir(&self.library.borrow(), &self.view);
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Import".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |h, cx| {
                for src in paths {
                    h.apply(|l| l.import_file(&src, &dir), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// "Link folder…": shows a folder from anywhere on disk as a project (files stay where they are).
    fn link_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Link folder".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = rx.await else { return };
            this.update(cx, |h, cx| {
                for dir in dirs {
                    if h.apply(|l| l.link_folder(&dir), cx).is_some() {
                        let name = Location::Linked(dir.canonicalize().unwrap_or(dir)).label();
                        h.go(View::Project(name), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn start_rename(&mut self, target: RenameTarget, window: &mut Window, cx: &mut Context<Self>) {
        let current = match &target {
            RenameTarget::File(p) => p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            RenameTarget::Project(n) => n.clone(),
        };
        let field = cx.new(|cx| TextField::new(window, cx));
        field.update(cx, |f, cx| {
            f.set_text(current, window);
            f.focus_select_all(window, cx);
        });
        let t = target.clone();
        let sub = cx.subscribe_in(&field, window, move |this, _, ev: &TextFieldEvent, _, cx| match ev {
            TextFieldEvent::Commit(name) => {
                this.rename = None;
                this.commit_rename(t.clone(), name, cx);
            }
            TextFieldEvent::Cancel | TextFieldEvent::Blurred => {
                this.rename = None;
                cx.notify();
            }
            TextFieldEvent::Changed(_) => {}
        });
        self.rename = Some((target, field, sub));
        cx.notify();
    }

    fn commit_rename(&mut self, target: RenameTarget, name: &str, cx: &mut Context<Self>) {
        let name = match validate_name(name) {
            Ok(n) => n,
            Err(e) => return self.set_status(e, cx),
        };
        match target {
            RenameTarget::File(p) => {
                if let Some(to) = self.apply(|l| l.rename_file(&p, &name), cx)
                    && self.selected.as_ref() == Some(&p)
                {
                    self.selected = Some(to);
                }
            }
            RenameTarget::Project(old) => {
                if self.apply(|l| l.rename_project(&old, &name), cx).is_some() && self.view == View::Project(old) {
                    self.view = View::Project(name);
                    self.refresh(cx);
                }
            }
        }
    }

    fn start_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| TextField::new(window, cx));
        field.update(cx, |f, cx| {
            f.set_placeholder("Project name");
            f.focus_select_all(window, cx);
        });
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &TextFieldEvent, _, cx| match ev {
            TextFieldEvent::Commit(name) => {
                this.new_project = None;
                match validate_name(name) {
                    Ok(n) => {
                        if this.apply(|l| l.create_project(&n), cx).is_some() {
                            this.go(View::Project(n), cx);
                        }
                    }
                    Err(e) => this.set_status(e, cx),
                }
            }
            TextFieldEvent::Cancel | TextFieldEvent::Blurred => {
                this.new_project = None;
                cx.notify();
            }
            TextFieldEvent::Changed(_) => {}
        });
        self.new_project = Some((field, sub));
        cx.notify();
    }

    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some((f, _)) = &self.search {
            return f.clone();
        }
        let field = cx.new(|cx| TextField::new(window, cx));
        field.update(cx, |f, _| f.set_placeholder("Search files"));
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &TextFieldEvent, _, cx| {
            if let TextFieldEvent::Changed(q) | TextFieldEvent::Commit(q) = ev {
                let q = q.trim().to_string();
                if q.is_empty() {
                    if matches!(this.view, View::Search(_)) {
                        this.view = this.prev_view.clone();
                        this.refresh(cx);
                    }
                } else if this.view != View::Search(q.clone()) {
                    if !matches!(this.view, View::Search(_)) {
                        this.prev_view = this.view.clone();
                    }
                    this.view = View::Search(q);
                    this.selected = None;
                    this.refresh(cx);
                }
            }
        });
        self.search = Some((field.clone(), sub));
        field
    }

    fn confirm(&mut self, window: &mut Window, msg: String, detail: &'static str, yes: &'static str, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let rx = window.prompt(PromptLevel::Warning, &msg, Some(detail), &[yes, "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if let Ok(0) = rx.await {
                this.update(cx, |h, cx| then(h, cx)).ok();
            }
        })
        .detach();
    }

    fn run(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match cmd {
            Cmd::Open { path, new_tab } => cx.emit(HomeEvent::Open { path, new_tab }),
            Cmd::OpenInWindow(path) => cx.emit(HomeEvent::OpenInWindow(path)),
            Cmd::LinkFolder => self.link_folder(cx),
            Cmd::Rename(p) => {
                self.selected = Some(p.clone());
                self.start_rename(RenameTarget::File(p), window, cx);
            }
            Cmd::Duplicate(p) => {
                self.apply(|l| l.duplicate_file(&p), cx);
            }
            Cmd::MoveTo { path, dir } => {
                if let Some(to) = self.apply(|l| l.move_file(&path, &dir), cx)
                    && self.selected.as_ref() == Some(&path)
                {
                    self.selected = Some(to);
                }
            }
            Cmd::Star { path, on } => {
                self.apply(|l| l.set_starred(&path, on), cx);
            }
            Cmd::Reveal(p) => {
                let dir = if p.is_dir() { p } else { p.parent().map(Path::to_path_buf).unwrap_or(p) };
                if let Err(e) = std::process::Command::new("xdg-open").arg(&dir).spawn() {
                    self.set_status(format!("Couldn't open {}: {e}", dir.display()), cx);
                }
            }
            Cmd::Trash(p) => {
                self.apply(|l| l.trash_file(&p), cx);
            }
            Cmd::OpenProject(n) => self.go(View::Project(n), cx),
            Cmd::RenameProject(n) => self.start_rename(RenameTarget::Project(n), window, cx),
            Cmd::DeleteProject { name, linked } => {
                let after = |h: &mut Self, name: String, cx: &mut Context<Self>| {
                    if h.apply(|l| l.delete_project(&name), cx).is_some() && h.view == View::Project(name) {
                        h.go(View::AllProjects, cx);
                    }
                };
                if linked {
                    after(self, name, cx);
                } else {
                    let msg = format!("Delete the project \"{name}\"?");
                    self.confirm(window, msg, "The project and its files move to the trash, where you can restore them.", "Delete", move |h, cx| after(h, name, cx), cx);
                }
            }
            Cmd::Restore(id) => {
                self.apply(|l| l.restore(&id), cx);
            }
            Cmd::DeleteForever(id) => {
                self.confirm(window, "Delete forever?".into(), "This can't be undone.", "Delete", move |h, cx| {
                    h.apply(|l| l.delete_forever(&id), cx);
                }, cx);
            }
            Cmd::EmptyTrash => {
                self.confirm(window, "Empty the trash?".into(), "Everything in it is deleted forever.", "Empty trash", |h, cx| {
                    h.apply(|l| l.empty_trash(), cx);
                }, cx);
            }
            Cmd::SetSort(s) => {
                self.sort = s;
                self.refresh(cx);
            }
        }
    }

    fn open_menu(&mut self, at: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some((at, items));
        cx.notify();
    }

    fn file_menu_for(&self, f: &FileEntry) -> Vec<MenuItem> {
        file_menu(f, &self.projects, &self.library.borrow().drafts_dir())
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Text fields handle their own keys; only act when Home itself has focus.
        if !self.focus.is_focused(window) {
            return;
        }
        let k = &ev.keystroke;
        if k.modifiers.control && k.key == "n" {
            return self.new_file(cx);
        }
        let Some(f) = self.selected_entry().cloned() else { return };
        match k.key.as_str() {
            "enter" => cx.emit(HomeEvent::Open { path: f.path, new_tab: k.modifiers.control }),
            "delete" | "backspace" => self.run(Cmd::Trash(f.path), window, cx),
            "f2" => self.run(Cmd::Rename(f.path), window, cx),
            "escape" => {
                self.selected = None;
                cx.notify();
            }
            _ => {}
        }
    }
}

// ---- Rendering -------------------------------------------------------------------

const BG_CONTENT: u32 = 0x1e1e1e;
const SIDEBAR_W: f32 = 240.;
const CARD_W: f32 = 224.;

fn icon(data: &'static str, color: u32) -> impl IntoElement {
    svg().size(px(16.)).flex_none().data(data.as_bytes()).text_color(rgb(color))
}

fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(12.))
        .rounded(px(4.))
        .text_color(rgb(if primary { 0xffffff } else { TEXT }))
        .bg(rgb(if primary { ACCENT } else { BG_FIELD }))
        .hover(|s| s.opacity(0.85))
        .child(label)
}

impl Home {
    fn nav_item(&self, id: impl Into<SharedString>, ico: &'static str, label: impl Into<SharedString>, active: bool, cx: &mut Context<Self>, on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id.into())
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .px(px(8.))
            .mx(px(8.))
            .rounded(px(4.))
            .text_color(rgb(TEXT))
            .when(active, |d| d.bg(rgb(BG_SELECTED)))
            .when(!active, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
            .child(icon(ico, if active { TEXT } else { TEXT_MUTED }))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(label.into()))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| on(this, window, cx)))
    }

    fn project_row(&self, p: &Project, section: &'static str, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let active = self.view == View::Project(p.name.clone());
        let (name, dir, menu_p) = (p.name.clone(), p.path.clone(), p.clone());
        let renaming = self.rename.as_ref().filter(|(t, ..)| *t == RenameTarget::Project(p.name.clone())).map(|(_, f, _)| f.clone());
        let n2 = name.clone();
        let mut row = self
            .nav_item(format!("{section}-{name}"), ICON_FOLDER, name.clone(), active, cx, move |this, _, cx| this.go(View::Project(n2.clone()), cx))
            .relative()
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_menu(ev.position, project_menu(&menu_p), cx)))
            .drag_over::<FileDrag>(|s, _, _, _| s.bg(rgb(BG_SELECTED)))
            .on_drop(cx.listener(move |this, d: &FileDrag, window, cx| this.run(Cmd::MoveTo { path: d.path.clone(), dir: dir.clone() }, window, cx)));
        if let Some(f) = renaming {
            row = row.child(div().absolute().inset_0().child(f));
        }
        row
    }

    fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let search = self.ensure_search(window, cx);
        let searching = matches!(self.view, View::Search(_));
        let view = self.view.clone();
        let drafts_dir = self.library.borrow().drafts_dir();
        let root = self.library.borrow().root().display().to_string();

        let mut projects = div().flex().flex_col();
        for p in self.projects.clone() {
            projects = projects.child(self.project_row(&p, "proj", cx));
        }
        if let Some((f, _)) = &self.new_project {
            projects = projects.child(div().px(px(16.)).py(px(2.)).child(f.clone()));
        }

        let mut starred = div().flex().flex_col();
        let (sfiles, sprojects) = self.starred.clone();
        let any_starred = !sfiles.is_empty() || !sprojects.is_empty();
        for p in &sprojects {
            starred = starred.child(self.project_row(p, "star-proj", cx));
        }
        for f in sfiles {
            let (path, menu_f) = (f.path.clone(), f.clone());
            starred = starred.child(
                self.nav_item(format!("star-{}", f.path.display()), ICON_FILE, f.name.clone(), false, cx, move |_, _, cx| cx.emit(HomeEvent::Open { path: path.clone(), new_tab: false }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        let items = this.file_menu_for(&menu_f);
                        this.open_menu(ev.position, items, cx)
                    })),
            );
        }

        let heading = |t: &'static str| div().px(px(16.)).pt(px(14.)).pb(px(4.)).text_size(px(11.)).text_color(rgb(TEXT_MUTED)).child(t);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SIDEBAR_W))
            .h_full()
            .bg(rgb(BG_PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div().flex().items_center().gap(px(6.)).px(px(16.)).py(px(12.)).child(icon(ICON_SEARCH, TEXT_MUTED)).child(div().flex_1().child(search)).when(searching, |d| {
                    d.child(icon_button("search-clear", "×").on_click(cx.listener(|this, _, _, cx| {
                        this.search = None;
                        this.view = this.prev_view.clone();
                        this.refresh(cx);
                    })))
                }),
            )
            .child(self.nav_item("nav-recents", ICON_CLOCK, "Recents", view == View::Recents, cx, |this, _, cx| this.go(View::Recents, cx)))
            .child(
                self.nav_item("nav-drafts", ICON_FILE, "Drafts", view == View::Drafts, cx, |this, _, cx| this.go(View::Drafts, cx))
                    .drag_over::<FileDrag>(|s, _, _, _| s.bg(rgb(BG_SELECTED)))
                    .on_drop(cx.listener(move |this, d: &FileDrag, window, cx| this.run(Cmd::MoveTo { path: d.path.clone(), dir: drafts_dir.clone() }, window, cx))),
            )
            .child(self.nav_item("nav-projects", ICON_FOLDER, "All projects", view == View::AllProjects, cx, |this, _, cx| this.go(View::AllProjects, cx)))
            .child(self.nav_item("nav-trash", ICON_TRASH, "Trash", view == View::Trash, cx, |this, _, cx| this.go(View::Trash, cx)))
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(any_starred, |d| d.child(heading("Starred")).child(starred))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pr(px(12.))
                            .child(heading("Projects"))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(2.))
                                    .child(
                                        svg_button("link-folder", ICON_LINK)
                                            .tooltip(|_, cx| cx.new(|_| crate::widgets::Tooltip("Link folder…".into())).into())
                                            .on_click(cx.listener(|this, _, window, cx| this.run(Cmd::LinkFolder, window, cx))),
                                    )
                                    .child(
                                        svg_button("new-project", ICON_PLUS)
                                            .tooltip(|_, cx| cx.new(|_| crate::widgets::Tooltip("New project".into())).into())
                                            .on_click(cx.listener(|this, _, window, cx| this.start_new_project(window, cx))),
                                    ),
                            ),
                    )
                    .child(projects),
            )
            .child(div().px(px(16.)).py(px(10.)).border_t_1().border_color(rgb(BORDER)).text_size(px(10.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().whitespace_nowrap().child(root))
    }

    fn thumb_box(&self, f: &FileEntry, w: f32, h: f32) -> gpui::Div {
        let thumb = self.thumbs.get(&(f.path.clone(), f.modified)).cloned().flatten();
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(rgb(BG_FIELD))
            .when_some(thumb, |d, t| d.child(img(t).size_full().object_fit(ObjectFit::Contain)))
    }

    fn name_or_rename(&self, f: &FileEntry) -> AnyElement {
        match self.rename.as_ref().filter(|(t, ..)| *t == RenameTarget::File(f.path.clone())) {
            Some((_, field, _)) => div().w_full().child(field.clone()).into_any_element(),
            None => div().overflow_hidden().whitespace_nowrap().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(f.name.clone()).into_any_element(),
        }
    }

    /// Shared click/drag/menu wiring of a file card or row.
    fn file_interactions(&self, base: gpui::Stateful<gpui::Div>, f: &FileEntry, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (p1, p2, p3) = (f.path.clone(), f.path.clone(), f.path.clone());
        let menu_f = f.clone();
        let drag = FileDrag { path: f.path.clone(), label: f.name.clone().into() };
        base.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
            window.focus(&this.focus, cx);
            this.menu = None;
            this.selected = Some(p1.clone());
            if ev.click_count() >= 2 || ev.modifiers().control {
                cx.emit(HomeEvent::Open { path: p1.clone(), new_tab: ev.modifiers().control });
            }
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Middle, cx.listener(move |_, _, _, cx| cx.emit(HomeEvent::Open { path: p2.clone(), new_tab: true })))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            this.selected = Some(p3.clone());
            let items = this.file_menu_for(&menu_f);
            this.open_menu(ev.position, items, cx);
        }))
        .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview(d.label.clone())))
    }

    fn file_card(&self, f: &FileEntry, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let selected = self.selected.as_ref() == Some(&f.path);
        let card = div()
            .id(SharedString::from(format!("card-{}", f.path.display())))
            .flex()
            .flex_col()
            .gap(px(6.))
            .w(px(CARD_W))
            .p(px(4.))
            .rounded(px(6.))
            .border_2()
            .border_color(if selected { rgb(ACCENT).into() } else { gpui::transparent_black() })
            .child(self.thumb_box(f, CARD_W - 16., (CARD_W - 16.) * 0.625))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .child(div().flex_1().min_w_0().child(self.name_or_rename(f)))
                    .when(f.starred, |d| d.child(icon(ICON_STAR_FILLED, TEXT_MUTED))),
            )
            .child(div().px(px(4.)).text_size(px(11.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().whitespace_nowrap().child(file_subtitle(f, &self.view)));
        self.file_interactions(card, f, cx)
    }

    fn file_row(&self, f: &FileEntry, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let selected = self.selected.as_ref() == Some(&f.path);
        let row = div()
            .id(SharedString::from(format!("row-{}", f.path.display())))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(40.))
            .px(px(12.))
            .rounded(px(4.))
            .when(selected, |d| d.bg(rgb(BG_SELECTED)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(BG_HOVER))))
            .child(self.thumb_box(f, 48., 30.))
            .child(div().flex_1().min_w_0().child(self.name_or_rename(f)))
            .child(div().w(px(160.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().whitespace_nowrap().child(f.location.label()))
            .child(div().w(px(140.)).text_color(rgb(TEXT_MUTED)).child(ago(f.modified)))
            .child(div().w(px(16.)).when(f.starred, |d| d.child(icon(ICON_STAR_FILLED, TEXT_MUTED))));
        self.file_interactions(row, f, cx)
    }

    fn project_card(&self, p: &Project, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (name, menu_p) = (p.name.clone(), p.clone());
        div()
            .id(SharedString::from(format!("pcard-{}", p.path.display())))
            .flex()
            .items_center()
            .gap(px(12.))
            .w(px(CARD_W + 40.))
            .p(px(12.))
            .rounded(px(6.))
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(svg().size(px(28.)).flex_none().data(ICON_FOLDER.as_bytes()).text_color(rgb(TEXT_MUTED)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().overflow_hidden().whitespace_nowrap().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(p.name.clone()))
                    .child(div().text_size(px(11.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().whitespace_nowrap().child(project_subtitle(p))),
            )
            .when(p.starred, |d| d.child(icon(ICON_STAR_FILLED, TEXT_MUTED)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(View::Project(name.clone()), cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_menu(ev.position, project_menu(&menu_p), cx)))
    }

    fn trash_row(&self, t: &TrashItem, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id1, id2) = (t.id.clone(), t.id.clone());
        let kind = if t.kind == TrashKind::File { "File" } else { "Project" };
        div()
            .id(SharedString::from(format!("trash-{}", t.id)))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(40.))
            .px(px(12.))
            .rounded(px(4.))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .child(icon(if t.kind == TrashKind::File { ICON_FILE } else { ICON_FOLDER }, TEXT_MUTED))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(rgb(TEXT)).child(t.name.clone()))
            .child(div().w(px(70.)).text_color(rgb(TEXT_MUTED)).child(kind))
            .child(div().w(px(140.)).text_color(rgb(TEXT_MUTED)).overflow_hidden().whitespace_nowrap().child(format!("From {}", trash_origin(t))))
            .child(div().w(px(120.)).text_color(rgb(TEXT_MUTED)).child(format!("Deleted {}", ago(t.deleted))))
            .child(button("restore", "Restore", false).on_click(cx.listener(move |this, _, window, cx| this.run(Cmd::Restore(id1.clone()), window, cx))))
            .child(button("forever", "Delete forever", false).on_click(cx.listener(move |this, _, window, cx| this.run(Cmd::DeleteForever(id2.clone()), window, cx))))
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.view.title();
        let project = match &self.view {
            View::Project(n) => self.projects.iter().find(|p| &p.name == n).cloned(),
            _ => None,
        };
        let query = if let View::Search(q) = &self.view { Some(q.clone()) } else { None };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(24.))
            .h(px(56.))
            .flex_none()
            .child(div().text_size(px(18.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(title))
            .when_some(query, |d, q| d.child(div().text_color(rgb(TEXT_MUTED)).child(format!("for \"{q}\""))))
            .when_some(project, |d, p| {
                d.child(svg_button("project-menu", ICON_MORE).on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_menu(ev.position, project_menu(&p), cx))))
            })
            .child(div().flex_1())
            .when(self.view == View::AllProjects, |d| {
                d.child(button("link-folder-btn", "Link folder…", false).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::LinkFolder, window, cx))))
            })
            .child(button("import", "Import", false).on_click(cx.listener(|this, _, _, cx| this.import(cx))))
            .child(button("open", "Open…", false).on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::OpenDialog))))
            .child(button("new-file", "New design file", true).on_click(cx.listener(|this, _, _, cx| this.new_file(cx))))
    }

    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = sort_label(self.sort, &self.view);
        let (sort, view, grid) = (self.sort, self.view.clone(), self.grid);
        let toggle = |id: &'static str, ico: &'static str, on: bool| svg_button(id, ico).size(px(24.)).when(on, |d| d.bg(rgb(BG_HOVER)));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(24.))
            .h(px(36.))
            .flex_none()
            .when(self.view.sortable(), |d| {
                d.child(
                    div()
                        .id("sort")
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .px(px(8.))
                        .rounded(px(4.))
                        .text_color(rgb(TEXT))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .child(label)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_menu(ev.position, sort_menu(sort, &view), cx))),
                )
            })
            .child(div().flex_1())
            .when(matches!(self.content, Content::Files(_)), |d| {
                d.child(toggle("view-grid", ICON_GRID, grid).on_click(cx.listener(|this, _, _, cx| {
                    this.grid = true;
                    cx.notify();
                })))
                .child(toggle("view-list", ICON_LIST, !grid).on_click(cx.listener(|this, _, _, cx| {
                    this.grid = false;
                    cx.notify();
                })))
            })
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.content.is_empty() {
            let (title, hint) = self.view.empty_text();
            let create = !matches!(self.view, View::Trash | View::Search(_) | View::AllProjects);
            return div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .size_full()
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(title))
                .child(div().text_color(rgb(TEXT_MUTED)).child(hint))
                .when(create, |d| d.child(div().mt(px(8.)).child(button("empty-new", "New design file", true).on_click(cx.listener(|this, _, _, cx| this.new_file(cx))))))
                .into_any_element();
        }
        let body = div().id("home-scroll").size_full().overflow_y_scroll().px(px(20.)).pb(px(24.));
        let body = match &self.content {
            Content::Files(files) if self.grid => {
                let files = files.clone();
                body.child(div().flex().flex_wrap().gap(px(12.)).children(files.iter().map(|f| self.file_card(f, cx))))
            }
            Content::Files(files) => {
                let files = files.clone();
                body.child(div().flex().flex_col().children(files.iter().map(|f| self.file_row(f, cx))))
            }
            Content::Projects(ps) => {
                let ps = ps.clone();
                body.child(div().flex().flex_wrap().gap(px(12.)).children(ps.iter().map(|p| self.project_card(p, cx))))
            }
            Content::Trash(items) => {
                let items = items.clone();
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().flex().justify_end().pb(px(8.)).child(button("empty-trash", "Empty trash", false).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::EmptyTrash, window, cx)))))
                        .children(items.iter().map(|t| self.trash_row(t, cx).into_any_element()).collect::<Vec<_>>()),
                )
            }
        };
        body.into_any_element()
    }

    fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (at, items) = self.menu.clone()?;
        let mut list = div()
            .id("home-menu")
            .occlude()
            .flex()
            .flex_col()
            .py(px(4.))
            .min_w(px(200.))
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(11.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        for (i, it) in items.into_iter().enumerate() {
            list = match it {
                MenuItem::Sep => list.child(div().my(px(4.)).h(px(1.)).bg(rgb(BORDER))),
                MenuItem::Item { label, cmd, checked } => list.child(
                    div()
                        .id(SharedString::from(format!("hm-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(24.))
                        .px(px(12.))
                        .text_color(rgb(TEXT))
                        .hover(|s| s.bg(rgb(ACCENT)))
                        .child(div().size(px(6.)).flex_none().rounded_full().when(checked, |d| d.bg(rgb(TEXT))))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| this.run(cmd.clone(), window, cx))),
                ),
            };
        }
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(list)).with_priority(2).into_any_element())
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.render_sidebar(window, cx);
        let header = self.render_header(cx);
        let toolbar = self.render_toolbar(cx);
        let body = self.render_body(cx);
        let menu = self.render_menu(cx);
        div()
            .id("home")
            .key_context("Home")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .flex()
            .size_full()
            .font_family(FONT)
            .text_size(px(12.))
            .bg(rgb(BG_CONTENT))
            .text_color(rgb(TEXT))
            .child(sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header)
                    .child(toolbar)
                    .child(div().flex_1().min_h_0().child(body))
                    .when_some(self.status.clone(), |d, s| d.child(div().px(px(24.)).h(px(28.)).flex().items_center().flex_none().border_t_1().border_color(rgb(BORDER)).text_color(rgb(WARNING)).child(s))),
            )
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_lib(tag: &str) -> Library {
        let dir = std::env::temp_dir().join(format!("fg-home-test-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        Library::open(&dir).unwrap()
    }

    fn labels(m: &[MenuItem]) -> Vec<String> {
        m.iter().filter_map(|i| if let MenuItem::Item { label, .. } = i { Some(label.clone()) } else { None }).collect()
    }

    #[test]
    fn views_list_what_they_should() {
        let mut lib = temp_lib("views");
        let a = lib.create_file(&lib.drafts_dir(), Some("Alpha")).unwrap();
        lib.create_file(&lib.drafts_dir(), Some("Beta")).unwrap();
        let p = lib.create_project("Site").unwrap();
        lib.create_file(&p, Some("Home")).unwrap();
        lib.record_open(&a).unwrap();

        let names = |c: Content| match c {
            Content::Files(v) => v.into_iter().map(|f| f.name).collect::<Vec<_>>(),
            _ => panic!("expected files"),
        };
        assert_eq!(names(load(&lib, &View::Drafts, Sort::Name)), ["Alpha", "Beta"]);
        assert_eq!(names(load(&lib, &View::Project("Site".into()), Sort::Name)), ["Home"]);
        assert_eq!(names(load(&lib, &View::Recents, Sort::Modified)), ["Alpha"]);
        assert_eq!(names(load(&lib, &View::Search("ho".into()), Sort::Name)), ["Home"]);
        assert!(names(load(&lib, &View::Project("Nope".into()), Sort::Name)).is_empty());
        assert!(matches!(load(&lib, &View::AllProjects, Sort::Name), Content::Projects(v) if v.len() == 1 && v[0].files == 1));
        assert!(load(&lib, &View::Trash, Sort::Name).is_empty());

        assert_eq!(target_dir(&lib, &View::Drafts), lib.drafts_dir());
        assert_eq!(target_dir(&lib, &View::Project("Site".into())), lib.project_dir("Site").unwrap());
        assert_eq!(target_dir(&lib, &View::Project("Gone".into())), lib.drafts_dir());
        assert_eq!(target_dir(&lib, &View::Recents), lib.drafts_dir());
    }

    #[test]
    fn menus_depend_on_what_was_clicked() {
        let mut lib = temp_lib("menus");
        let f = lib.create_file(&lib.drafts_dir(), Some("Logo")).unwrap();
        lib.create_project("Site").unwrap();
        let outside = std::env::temp_dir().join(format!("fg-home-linked-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        lib.link_folder(&outside).unwrap();
        let projects = lib.projects();
        let entry = lib.drafts(Sort::Name).remove(0);
        assert_eq!(entry.path, f);

        let m = labels(&file_menu(&entry, &projects, &lib.drafts_dir()));
        assert!(m.contains(&"Open in new tab".to_string()) && m.contains(&"Move to Site".to_string()));
        assert!(!m.contains(&"Move to Drafts".to_string()), "already in Drafts");
        assert!(m.contains(&"Add to starred".to_string()));
        let mut starred = entry.clone();
        starred.starred = true;
        assert!(labels(&file_menu(&starred, &projects, &lib.drafts_dir())).contains(&"Remove from starred".to_string()));

        let site = projects.iter().find(|p| p.name == "Site").unwrap();
        let linked = projects.iter().find(|p| is_linked(p)).unwrap();
        let (ms, ml) = (labels(&project_menu(site)), labels(&project_menu(linked)));
        assert!(ms.contains(&"Rename".to_string()) && ms.contains(&"Delete project".to_string()));
        assert!(!ml.contains(&"Rename".to_string()) && ml.contains(&"Remove linked folder".to_string()));
        assert!(project_menu(linked).iter().any(|i| matches!(i, MenuItem::Item { cmd: Cmd::DeleteProject { linked: true, .. }, .. })));
    }

    #[test]
    fn labels_names_and_sorting() {
        assert_eq!(sort_label(Sort::Modified, &View::Recents), "Last opened");
        assert_eq!(sort_label(Sort::Modified, &View::Drafts), "Last modified");
        assert_eq!(sort_label(Sort::Created, &View::Drafts), "Date created");
        let m = sort_menu(Sort::Name, &View::Drafts);
        assert_eq!(labels(&m), ["Last modified", "Name", "Date created"]);
        assert!(matches!(&m[1], MenuItem::Item { checked: true, .. }) && matches!(&m[0], MenuItem::Item { checked: false, .. }));

        assert_eq!(validate_name("  Logo  ").unwrap(), "Logo");
        assert_eq!(validate_name("a/b").unwrap(), "a-b");
        assert!(validate_name("   ").is_err());

        assert!(View::Recents.shows_location() && View::Search("x".into()).shows_location() && !View::Drafts.shows_location());
        assert!(!View::Trash.sortable());
        assert_eq!(View::Project("Site".into()).title(), "Site");
        assert_eq!(View::Search("q".into()).title(), "Search results");
        assert!(View::Drafts.empty_text().0.contains("drafts"));
    }

    #[test]
    fn subtitles() {
        let mut lib = temp_lib("subtitles");
        let f = lib.create_file(&lib.drafts_dir(), Some("Logo")).unwrap();
        lib.record_open(&f).unwrap();
        let e = lib.recents().remove(0);
        assert_eq!(file_subtitle(&e, &View::Recents), "Opened just now · Drafts");
        assert_eq!(file_subtitle(&e, &View::Drafts), "Edited just now");
        let p = lib.create_project("Site").unwrap();
        lib.create_file(&p, None).unwrap();
        assert_eq!(project_subtitle(&lib.projects()[0]), "1 file · Edited just now");
        let id = lib.trash_file(&f).unwrap();
        let t = lib.trash().iter().find(|t| t.id == id).unwrap();
        assert_eq!(trash_origin(t), "Drafts");
    }
}
