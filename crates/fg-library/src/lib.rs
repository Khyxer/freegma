//! The file library: where Freegma documents live and how they are managed,
//! like Figma's file browser but local. No UI here, so the app, the CLI and
//! agents (MCP) share the same behavior.
//!
//! Layout on disk (root = `$FG_LIBRARY` or `~/Freegma`):
//!
//! ```text
//! Drafts/*.fgm                 files outside any project
//! Projects/<project>/*.fgm     one folder per project
//! .freegma/library.json        starred, recents, linked folders, trash records
//! .freegma/trash/<id>/<name>   trashed files and projects (restorable)
//! .freegma/thumbnails/*.png    thumbnails cached by path + modification time
//! ```
//!
//! Folders outside the root can be linked as projects ("linked folders").

use anyhow::{Context, Result, anyhow, bail};
use fg_model::Document;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const EXTENSION: &str = "fgm";
const RECENTS_MAX: usize = 50;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// "just now", "5 minutes ago", "3 days ago"… for `then` (Unix seconds).
pub fn ago(then: u64) -> String {
    let d = now().saturating_sub(then);
    let (n, unit) = match d {
        0..60 => return "just now".into(),
        60..3600 => (d / 60, "minute"),
        3600..86_400 => (d / 3600, "hour"),
        86_400..2_592_000 => (d / 86_400, "day"),
        2_592_000..31_536_000 => (d / 2_592_000, "month"),
        _ => (d / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Where a file or project lives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Location {
    Drafts,
    Project(String),
    /// A linked folder outside the library (its path).
    Linked(PathBuf),
    /// Anywhere else on disk (opened with "Open…").
    External,
}

impl Location {
    pub fn label(&self) -> String {
        match self {
            Location::Drafts => "Drafts".into(),
            Location::Project(n) => n.clone(),
            Location::Linked(p) => p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
            Location::External => "Other files".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileEntry {
    pub path: PathBuf,
    /// File name without extension.
    pub name: String,
    pub location: Location,
    /// Last modification (Unix seconds).
    pub modified: u64,
    pub created: u64,
    pub size: u64,
    pub starred: bool,
    /// When it was last opened, for recents (Unix seconds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
    pub location: Location,
    pub files: usize,
    /// Latest modification of its files (or of the folder).
    pub modified: u64,
    pub starred: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrashKind {
    File,
    Project,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrashItem {
    pub id: String,
    pub name: String,
    pub kind: TrashKind,
    /// Where it was, to restore it.
    pub original: PathBuf,
    pub deleted: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Sort {
    #[default]
    Modified,
    Name,
    Created,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Recent {
    path: PathBuf,
    opened: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Meta {
    #[serde(default)]
    starred: Vec<PathBuf>,
    #[serde(default)]
    recents: Vec<Recent>,
    #[serde(default)]
    linked: Vec<PathBuf>,
    #[serde(default)]
    trash: Vec<TrashItem>,
}

pub struct Library {
    root: PathBuf,
    meta: Meta,
}

/// A name valid as a file or folder name (no separators, not empty).
pub fn clean_name(name: &str) -> Result<String> {
    let n: String = name.trim().chars().map(|c| if matches!(c, '/' | '\\' | '\0') { '-' } else { c }).collect();
    let n = n.trim_matches('.').trim().to_string();
    if n.is_empty() {
        bail!("the name can't be empty");
    }
    Ok(n)
}

fn stem(p: &Path) -> String {
    p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

fn is_doc(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == EXTENSION) && p.is_file()
}

/// `dir/<base>.fgm`, or `dir/<base> 2.fgm`… if taken.
fn unique_file(dir: &Path, base: &str) -> PathBuf {
    let mut p = dir.join(format!("{base}.{EXTENSION}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} {n}.{EXTENSION}"));
        n += 1;
    }
    p
}

fn unique_dir(parent: &Path, base: &str) -> PathBuf {
    let mut p = parent.join(base);
    let mut n = 2;
    while p.exists() {
        p = parent.join(format!("{base} {n}"));
        n += 1;
    }
    p
}

/// Moves a file or folder, across filesystems if needed.
fn move_path(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_recursive(from, to)?;
    if from.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) }.with_context(|| format!("removing {}", from.display()))
}

fn copy_recursive(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
    }
    Ok(())
}

impl Library {
    /// The library at `$FG_LIBRARY`, or `~/Freegma`.
    pub fn default_root() -> PathBuf {
        if let Some(p) = std::env::var_os("FG_LIBRARY").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        std::env::var_os("HOME").map_or_else(|| PathBuf::from("Freegma"), |h| PathBuf::from(h).join("Freegma"))
    }

    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_root())
    }

    /// Opens (creating if needed) the library at `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        for d in ["Drafts", "Projects", ".freegma/trash", ".freegma/thumbnails"] {
            std::fs::create_dir_all(root.join(d)).with_context(|| format!("creating {}", root.join(d).display()))?;
        }
        let root = root.canonicalize().unwrap_or(root);
        let meta = std::fs::read(root.join(".freegma/library.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Self { root, meta })
    }

    /// Re-reads the metadata (another process, like an agent, may have changed it).
    pub fn reload(&mut self) {
        if let Ok(b) = std::fs::read(self.root.join(".freegma/library.json"))
            && let Ok(m) = serde_json::from_slice(&b)
        {
            self.meta = m;
        }
    }

    fn save_meta(&self) -> Result<()> {
        let path = self.root.join(".freegma/library.json");
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.meta)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn drafts_dir(&self) -> PathBuf {
        self.root.join("Drafts")
    }

    fn projects_dir(&self) -> PathBuf {
        self.root.join("Projects")
    }

    fn trash_dir(&self) -> PathBuf {
        self.root.join(".freegma/trash")
    }

    /// Folder of a project (library project or linked folder name).
    pub fn project_dir(&self, name: &str) -> Result<PathBuf> {
        let p = self.projects_dir().join(name);
        if p.is_dir() {
            return Ok(p);
        }
        self.meta
            .linked
            .iter()
            .find(|l| Location::Linked((*l).clone()).label() == name || l.as_path() == Path::new(name))
            .cloned()
            .ok_or_else(|| anyhow!("no project named '{name}'"))
    }

    /// Where `path` is.
    pub fn location_of(&self, path: &Path) -> Location {
        let Some(dir) = path.parent() else { return Location::External };
        if dir == self.drafts_dir() {
            return Location::Drafts;
        }
        if dir.parent() == Some(self.projects_dir().as_path()) {
            return Location::Project(dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
        }
        if let Some(l) = self.meta.linked.iter().find(|l| l.as_path() == dir) {
            return Location::Linked(l.clone());
        }
        Location::External
    }

    /// Whether `path` is managed by the library (drafts, projects, linked
    /// folders): those files save automatically.
    pub fn contains(&self, path: &Path) -> bool {
        self.location_of(path) != Location::External
    }

    fn entry(&self, path: &Path) -> Option<FileEntry> {
        let m = std::fs::metadata(path).ok()?;
        Some(FileEntry {
            path: path.to_path_buf(),
            name: stem(path),
            location: self.location_of(path),
            modified: secs(m.modified()),
            created: secs(m.created()).max(0),
            size: m.len(),
            starred: self.meta.starred.iter().any(|s| s == path),
            opened: self.meta.recents.iter().find(|r| r.path == path).map(|r| r.opened),
        })
    }

    /// Documents directly inside `dir`.
    pub fn files_in(&self, dir: &Path, sort: Sort) -> Vec<FileEntry> {
        let mut v: Vec<FileEntry> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| is_doc(p)).filter_map(|p| self.entry(&p)).collect())
            .unwrap_or_default();
        sort_files(&mut v, sort);
        v
    }

    pub fn drafts(&self, sort: Sort) -> Vec<FileEntry> {
        self.files_in(&self.drafts_dir(), sort)
    }

    pub fn project_files(&self, name: &str, sort: Sort) -> Result<Vec<FileEntry>> {
        Ok(self.files_in(&self.project_dir(name)?, sort))
    }

    /// Library projects, then linked folders.
    pub fn projects(&self) -> Vec<Project> {
        let mut dirs: Vec<(PathBuf, Location)> = std::fs::read_dir(self.projects_dir())
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .map(|p| {
                        let name = p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                        (p, Location::Project(name))
                    })
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort_by_key(|(p, _)| stem(p).to_lowercase());
        dirs.extend(self.meta.linked.iter().filter(|l| l.is_dir()).map(|l| (l.clone(), Location::Linked(l.clone()))));
        dirs.into_iter()
            .map(|(path, location)| {
                let files = self.files_in(&path, Sort::Modified);
                let folder = secs(std::fs::metadata(&path).and_then(|m| m.modified()));
                Project {
                    name: location.label(),
                    modified: files.first().map_or(folder, |f| f.modified.max(folder)),
                    files: files.len(),
                    starred: self.meta.starred.iter().any(|s| s == &path),
                    path,
                    location,
                }
            })
            .collect()
    }

    /// Every document: drafts, projects and linked folders.
    pub fn all_files(&self, sort: Sort) -> Vec<FileEntry> {
        let mut v = self.drafts(Sort::Name);
        for p in self.projects() {
            v.extend(self.files_in(&p.path, Sort::Name));
        }
        sort_files(&mut v, sort);
        v
    }

    /// Files whose name contains `query` (case-insensitive), library and recents.
    pub fn search(&self, query: &str, sort: Sort) -> Vec<FileEntry> {
        let q = query.trim().to_lowercase();
        let mut v = self.all_files(sort);
        for r in self.recents() {
            if !v.iter().any(|f| f.path == r.path) {
                v.push(r);
            }
        }
        v.retain(|f| f.name.to_lowercase().contains(&q) || f.location.label().to_lowercase().contains(&q));
        sort_files(&mut v, sort);
        v
    }

    /// Recently opened files that still exist, newest first.
    pub fn recents(&self) -> Vec<FileEntry> {
        self.meta.recents.iter().filter(|r| is_doc(&r.path)).filter_map(|r| self.entry(&r.path)).collect()
    }

    /// Starred files (existing) and starred projects.
    pub fn starred(&self) -> (Vec<FileEntry>, Vec<Project>) {
        let files = self.meta.starred.iter().filter(|p| is_doc(p)).filter_map(|p| self.entry(p)).collect();
        let projects = self.projects().into_iter().filter(|p| p.starred).collect();
        (files, projects)
    }

    /// Records that `path` was opened (front of recents).
    pub fn record_open(&mut self, path: &Path) -> Result<()> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.meta.recents.retain(|r| r.path != path);
        self.meta.recents.insert(0, Recent { path, opened: now() });
        self.meta.recents.truncate(RECENTS_MAX);
        self.save_meta()
    }

    pub fn forget_recent(&mut self, path: &Path) -> Result<()> {
        self.meta.recents.retain(|r| r.path != path);
        self.save_meta()
    }

    pub fn set_starred(&mut self, path: &Path, starred: bool) -> Result<()> {
        self.meta.starred.retain(|s| s != path);
        if starred {
            self.meta.starred.push(path.to_path_buf());
        }
        self.save_meta()
    }

    pub fn is_starred(&self, path: &Path) -> bool {
        self.meta.starred.iter().any(|s| s == path)
    }

    // ---- Files ---------------------------------------------------------------

    /// A new empty document in `dir` (default name "Untitled").
    pub fn create_file(&mut self, dir: &Path, name: Option<&str>) -> Result<PathBuf> {
        let base = clean_name(name.unwrap_or("Untitled"))?;
        std::fs::create_dir_all(dir)?;
        let path = unique_file(dir, &base);
        write_atomic(&path, &Document::new(1).to_bytes())?;
        Ok(path)
    }

    /// Copies an outside document into `dir`.
    pub fn import_file(&mut self, src: &Path, dir: &Path) -> Result<PathBuf> {
        let bytes = std::fs::read(src).with_context(|| format!("reading {}", src.display()))?;
        Document::from_bytes(&bytes, 1).map_err(|e| anyhow!("{} isn't a Freegma file: {e}", src.display()))?;
        let path = unique_file(dir, &stem(src));
        write_atomic(&path, &bytes)?;
        Ok(path)
    }

    /// Renames a document (keeps its folder); returns the new path.
    pub fn rename_file(&mut self, path: &Path, name: &str) -> Result<PathBuf> {
        let name = clean_name(name)?;
        let dir = path.parent().ok_or_else(|| anyhow!("bad path"))?;
        if stem(path) == name {
            return Ok(path.to_path_buf());
        }
        let to = unique_file(dir, &name);
        std::fs::rename(path, &to).with_context(|| format!("renaming {}", path.display()))?;
        self.moved(path, &to)?;
        Ok(to)
    }

    /// "<name> copy" next to the original.
    pub fn duplicate_file(&mut self, path: &Path) -> Result<PathBuf> {
        let dir = path.parent().ok_or_else(|| anyhow!("bad path"))?;
        let to = unique_file(dir, &format!("{} copy", stem(path)));
        std::fs::copy(path, &to).with_context(|| format!("copying {}", path.display()))?;
        Ok(to)
    }

    /// Moves a document to another folder (drafts, a project…).
    pub fn move_file(&mut self, path: &Path, dir: &Path) -> Result<PathBuf> {
        if path.parent() == Some(dir) {
            return Ok(path.to_path_buf());
        }
        std::fs::create_dir_all(dir)?;
        let to = unique_file(dir, &stem(path));
        move_path(path, &to)?;
        self.moved(path, &to)?;
        Ok(to)
    }

    /// Keeps starred/recents pointing at a moved file.
    fn moved(&mut self, from: &Path, to: &Path) -> Result<()> {
        for s in &mut self.meta.starred {
            if s == from {
                *s = to.to_path_buf();
            }
        }
        for r in &mut self.meta.recents {
            if r.path == from {
                r.path = to.to_path_buf();
            }
        }
        self.save_meta()
    }

    fn to_trash(&mut self, path: &Path, kind: TrashKind) -> Result<String> {
        let id = format!("{}-{}", now(), sha1_smol::Sha1::from(path.to_string_lossy().as_bytes()).digest().to_string().get(..8).unwrap_or("0"));
        let name = path.file_name().ok_or_else(|| anyhow!("bad path"))?.to_owned();
        let dir = self.trash_dir().join(&id);
        std::fs::create_dir_all(&dir)?;
        move_path(path, &dir.join(&name))?;
        let label = if kind == TrashKind::File { stem(path) } else { name.to_string_lossy().into_owned() };
        self.meta.trash.insert(0, TrashItem { id: id.clone(), name: label, kind, original: path.to_path_buf(), deleted: now() });
        self.meta.starred.retain(|s| !s.starts_with(path));
        self.meta.recents.retain(|r| !r.path.starts_with(path));
        self.save_meta()?;
        Ok(id)
    }

    /// Moves a document to the trash; returns its trash id.
    pub fn trash_file(&mut self, path: &Path) -> Result<String> {
        if !path.is_file() {
            bail!("{} doesn't exist", path.display());
        }
        self.to_trash(path, TrashKind::File)
    }

    pub fn trash(&self) -> &[TrashItem] {
        &self.meta.trash
    }

    /// Puts a trashed item back where it was (renamed if the name is taken).
    pub fn restore(&mut self, id: &str) -> Result<PathBuf> {
        let i = self.meta.trash.iter().position(|t| t.id == id).ok_or_else(|| anyhow!("nothing in the trash with id {id}"))?;
        let item = self.meta.trash[i].clone();
        let from = self.trash_dir().join(&item.id).join(item.original.file_name().ok_or_else(|| anyhow!("bad path"))?);
        let parent = item.original.parent().ok_or_else(|| anyhow!("bad path"))?;
        std::fs::create_dir_all(parent)?;
        let to = match item.kind {
            TrashKind::File => unique_file(parent, &stem(&item.original)),
            TrashKind::Project => unique_dir(parent, &item.name),
        };
        move_path(&from, &to)?;
        std::fs::remove_dir_all(self.trash_dir().join(&item.id)).ok();
        self.meta.trash.remove(i);
        self.save_meta()?;
        Ok(to)
    }

    pub fn delete_forever(&mut self, id: &str) -> Result<()> {
        let i = self.meta.trash.iter().position(|t| t.id == id).ok_or_else(|| anyhow!("nothing in the trash with id {id}"))?;
        std::fs::remove_dir_all(self.trash_dir().join(id)).ok();
        self.meta.trash.remove(i);
        self.save_meta()
    }

    pub fn empty_trash(&mut self) -> Result<()> {
        for t in std::mem::take(&mut self.meta.trash) {
            std::fs::remove_dir_all(self.trash_dir().join(&t.id)).ok();
        }
        self.save_meta()
    }

    // ---- Projects ------------------------------------------------------------

    pub fn create_project(&mut self, name: &str) -> Result<PathBuf> {
        let name = clean_name(name)?;
        let p = self.projects_dir().join(&name);
        if p.exists() {
            bail!("a project named '{name}' already exists");
        }
        std::fs::create_dir_all(&p)?;
        Ok(p)
    }

    /// Renames a library project (linked folders keep their name on disk).
    pub fn rename_project(&mut self, name: &str, new_name: &str) -> Result<PathBuf> {
        let new_name = clean_name(new_name)?;
        let from = self.projects_dir().join(name);
        if !from.is_dir() {
            bail!("no project named '{name}' (linked folders can't be renamed here)");
        }
        let to = self.projects_dir().join(&new_name);
        if to.exists() {
            bail!("a project named '{new_name}' already exists");
        }
        std::fs::rename(&from, &to)?;
        let fix = |p: &mut PathBuf| {
            if let Ok(rest) = p.strip_prefix(&from) {
                *p = to.join(rest);
            }
        };
        self.meta.starred.iter_mut().for_each(fix);
        self.meta.recents.iter_mut().for_each(|r| fix(&mut r.path));
        self.save_meta()?;
        Ok(to)
    }

    /// Moves a library project (with its files) to the trash; a linked folder
    /// is only unlinked.
    pub fn delete_project(&mut self, name: &str) -> Result<Option<String>> {
        let dir = self.project_dir(name)?;
        if self.meta.linked.contains(&dir) {
            self.unlink_folder(&dir)?;
            return Ok(None);
        }
        self.to_trash(&dir, TrashKind::Project).map(Some)
    }

    /// Shows an outside folder as a project.
    pub fn link_folder(&mut self, dir: &Path) -> Result<()> {
        let dir = dir.canonicalize().with_context(|| format!("{} doesn't exist", dir.display()))?;
        if !dir.is_dir() {
            bail!("{} isn't a folder", dir.display());
        }
        if dir.starts_with(&self.root) {
            bail!("that folder is already inside the library");
        }
        if !self.meta.linked.contains(&dir) {
            self.meta.linked.push(dir);
        }
        self.save_meta()
    }

    pub fn unlink_folder(&mut self, dir: &Path) -> Result<()> {
        self.meta.linked.retain(|l| l != dir);
        self.save_meta()
    }

    // ---- Thumbnails ----------------------------------------------------------

    fn thumb_path(&self, path: &Path, modified: u64) -> PathBuf {
        let h = sha1_smol::Sha1::from(path.to_string_lossy().as_bytes()).digest().to_string();
        self.root.join(".freegma/thumbnails").join(format!("{h}-{modified}.png"))
    }

    /// The cached thumbnail of `path` if it is up to date.
    pub fn cached_thumbnail(&self, path: &Path) -> Option<PathBuf> {
        let m = secs(std::fs::metadata(path).and_then(|m| m.modified()));
        Some(self.thumb_path(path, m)).filter(|t| t.exists())
    }

    /// The thumbnail of `path`, rendering it if missing or stale (slow: call
    /// it off the UI thread).
    pub fn thumbnail(&self, path: &Path) -> Result<PathBuf> {
        if let Some(t) = self.cached_thumbnail(path) {
            return Ok(t);
        }
        let doc = Document::from_bytes(&std::fs::read(path)?, 1).map_err(|e| anyhow!("{e}"))?;
        self.write_thumbnail(path, &doc)
    }

    /// Renders and caches the thumbnail of `doc`, saved at `path` (call after
    /// saving, so it matches the file's modification time). Drops older ones.
    pub fn write_thumbnail(&self, path: &Path, doc: &Document) -> Result<PathBuf> {
        let m = secs(std::fs::metadata(path).and_then(|m| m.modified()));
        let out = self.thumb_path(path, m);
        let png = render_thumbnail(doc)?;
        let prefix = out.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once('-')).map(|(h, _)| format!("{h}-")).unwrap_or_default();
        if let Ok(rd) = std::fs::read_dir(out.parent().expect("thumbnail dir")) {
            for e in rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix)) {
                std::fs::remove_file(e.path()).ok();
            }
        }
        write_atomic(&out, &png)?;
        Ok(out)
    }
}

/// PNG of the first page's content (at most 640 px), on the page background.
pub fn render_thumbnail(doc: &Document) -> Result<Vec<u8>> {
    let page = *doc.pages().first().ok_or_else(|| anyhow!("document has no pages"))?;
    let bg = doc
        .get(page)
        .and_then(|p| {
            p.props.fills.iter().find_map(|f| match f {
                fg_model::Paint::Solid { color, visible: true, .. } => Some(*color),
                _ => None,
            })
        })
        .unwrap_or(fg_model::Color::from_hex_u32(0x1E1E1E));
    let e = fg_render::cpu::export_png(doc, page, 4.0, 640, Some(bg))?;
    Ok(e.png)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp-write");
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", path.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn sort_files(v: &mut [FileEntry], sort: Sort) {
    match sort {
        Sort::Modified => v.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name))),
        Sort::Created => v.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.name.cmp(&b.name))),
        Sort::Name => v.sort_by_key(|a| a.name.to_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_lib(tag: &str) -> Library {
        let dir = std::env::temp_dir().join(format!("fg-library-test-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        Library::open(&dir).unwrap()
    }

    #[test]
    fn files_projects_rename_move_duplicate() {
        let mut lib = temp_lib("files");
        let a = lib.create_file(&lib.drafts_dir(), None).unwrap();
        let b = lib.create_file(&lib.drafts_dir(), None).unwrap();
        assert_eq!((stem(&a), stem(&b)), ("Untitled".into(), "Untitled 2".into()));
        assert_eq!(lib.location_of(&a), Location::Drafts);
        assert!(lib.contains(&a));

        let p = lib.create_project("Website").unwrap();
        assert!(lib.create_project("Website").is_err());
        let moved = lib.move_file(&a, &p).unwrap();
        assert_eq!(lib.location_of(&moved), Location::Project("Website".into()));
        assert_eq!(lib.drafts(Sort::Name).len(), 1);
        let renamed = lib.rename_file(&moved, "Home page").unwrap();
        assert_eq!(lib.project_files("Website", Sort::Name).unwrap()[0].name, "Home page");
        let copy = lib.duplicate_file(&renamed).unwrap();
        assert_eq!(stem(&copy), "Home page copy");
        assert!(Document::from_bytes(&std::fs::read(&copy).unwrap(), 1).is_ok());

        let projects = lib.projects();
        assert_eq!((projects.len(), projects[0].files), (1, 2));
        assert_eq!(lib.all_files(Sort::Name).len(), 3);
        assert_eq!(lib.search("home", Sort::Name).len(), 2);
        assert_eq!(lib.search("website", Sort::Name).len(), 2, "matches the project name too");

        // Renaming the project keeps stars pointing at its files.
        lib.set_starred(&renamed, true).unwrap();
        let p2 = lib.rename_project("Website", "Site").unwrap();
        assert_eq!(lib.starred().0[0].path, p2.join("Home page.fgm"));
        assert!(clean_name("  ").is_err());
        assert_eq!(clean_name("a/b").unwrap(), "a-b");
    }

    #[test]
    fn trash_restore_and_empty() {
        let mut lib = temp_lib("trash");
        let f = lib.create_file(&lib.drafts_dir(), Some("Logo")).unwrap();
        lib.set_starred(&f, true).unwrap();
        lib.record_open(&f).unwrap();
        let id = lib.trash_file(&f).unwrap();
        assert!(!f.exists());
        assert!(lib.starred().0.is_empty() && lib.recents().is_empty());
        assert_eq!(lib.trash()[0].name, "Logo");
        // Same name taken meanwhile: restored as "Logo 2".
        lib.create_file(&lib.drafts_dir(), Some("Logo")).unwrap();
        let back = lib.restore(&id).unwrap();
        assert_eq!(stem(&back), "Logo 2");
        assert!(lib.trash().is_empty());

        let p = lib.create_project("Old").unwrap();
        lib.create_file(&p, None).unwrap();
        let pid = lib.delete_project("Old").unwrap().unwrap();
        assert!(lib.projects().is_empty());
        let restored = lib.restore(&pid).unwrap();
        assert_eq!(lib.files_in(&restored, Sort::Name).len(), 1);
        lib.trash_file(&back).unwrap();
        lib.empty_trash().unwrap();
        assert!(lib.trash().is_empty());
        assert!(std::fs::read_dir(lib.trash_dir()).unwrap().next().is_none());
    }

    #[test]
    fn recents_linked_folders_and_metadata_persist() {
        let mut lib = temp_lib("meta");
        let f = lib.create_file(&lib.drafts_dir(), None).unwrap();
        let g = lib.create_file(&lib.drafts_dir(), None).unwrap();
        lib.record_open(&f).unwrap();
        lib.record_open(&g).unwrap();
        lib.record_open(&f).unwrap();
        assert_eq!(lib.recents().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), vec![f.clone(), g.clone()]);

        let outside = std::env::temp_dir().join(format!("fg-library-linked-{}", std::process::id()));
        std::fs::remove_dir_all(&outside).ok();
        std::fs::create_dir_all(&outside).unwrap();
        lib.link_folder(&outside).unwrap();
        let linked = lib.projects().into_iter().find(|p| matches!(p.location, Location::Linked(_))).unwrap();
        let inside = lib.create_file(&linked.path, Some("External")).unwrap();
        assert!(lib.contains(&inside));
        assert!(lib.link_folder(&lib.drafts_dir()).is_err());

        let again = Library::open(lib.root()).unwrap();
        assert_eq!(again.recents().len(), 2);
        assert_eq!(again.projects().len(), 1);
        // Deleting a linked project only unlinks it.
        let mut again = again;
        assert_eq!(again.delete_project(&linked.name).unwrap(), None);
        assert!(inside.exists());
    }

    #[test]
    fn thumbnails_are_cached_by_modification() {
        let mut lib = temp_lib("thumbs");
        let f = lib.create_file(&lib.drafts_dir(), None).unwrap();
        assert!(lib.cached_thumbnail(&f).is_none());
        let t = lib.thumbnail(&f).unwrap();
        assert!(t.exists());
        assert_eq!(lib.cached_thumbnail(&f), Some(t));
        assert_eq!(ago(now()), "just now");
        assert_eq!(ago(now() - 7200), "2 hours ago");
        assert_eq!(ago(now() - 86_400), "1 day ago");
    }
}
