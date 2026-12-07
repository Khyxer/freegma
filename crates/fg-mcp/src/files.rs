//! The `files` tool: the user's document library (drafts, projects, trash,
//! starred, recents) through `fg-library`. Works the same live or headless,
//! since the library is on disk; only "open" depends on the backend.

use fg_library::{Library, Location, Sort};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilesAction {
    List,
    Open,
    Create,
    CreateProject,
    Rename,
    Duplicate,
    Move,
    Trash,
    Restore,
    Star,
    Link,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Recents,
    Drafts,
    Project,
    All,
    Starred,
    Projects,
    Trash,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilesParams {
    /// open: work on `path` (no path: which file is open). create: new file in `project` (default
    /// Drafts) named `name`. rename: file `path` or `project` to `name`. move: `path` to `project`
    /// ("Drafts"). trash: `path` or `project` (a linked folder is only unlinked). restore: trash `id`. star: `path`, `starred`.
    /// link: show the folder `path` as a project, files staying where they are.
    pub action: Option<FilesAction>,
    /// For list (default recents). "projects" lists projects; "trash" the trash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// File path, as returned by list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// For list: search file and project names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Trash item id (restore).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
}

fn file_json(f: &fg_library::FileEntry) -> Value {
    let mut v = json!({"path": f.path.display().to_string(), "name": f.name, "location": f.location.label(), "edited": fg_library::ago(f.modified)});
    if f.starred {
        v["starred"] = true.into();
    }
    v
}

fn dir_for(lib: &Library, project: Option<&str>) -> anyhow::Result<PathBuf> {
    match project {
        None => Ok(lib.drafts_dir()),
        Some(p) if p.eq_ignore_ascii_case("drafts") => Ok(lib.drafts_dir()),
        Some(p) => lib.project_dir(p),
    }
}

fn need<'a>(v: &'a Option<String>, what: &str) -> anyhow::Result<&'a str> {
    v.as_deref().ok_or_else(|| anyhow::anyhow!("pass \"{what}\""))
}

/// Runs every action except `open`.
pub fn run(p: &FilesParams) -> anyhow::Result<Value> {
    let mut lib = Library::open_default()?;
    let path = p.path.as_deref().map(Path::new);
    Ok(match p.action.unwrap_or(FilesAction::List) {
        FilesAction::List => {
            if let Some(q) = p.query.as_deref().filter(|q| !q.trim().is_empty()) {
                return Ok(json!({"files": lib.search(q, Sort::Modified).iter().map(file_json).collect::<Vec<_>>()}));
            }
            match p.scope.unwrap_or_default() {
                Scope::Projects => json!({"projects": lib.projects().iter().map(|pr| json!({
                    "name": pr.name, "files": pr.files, "edited": fg_library::ago(pr.modified),
                    "linked_folder": matches!(pr.location, Location::Linked(_)), "path": pr.path.display().to_string()})).collect::<Vec<_>>()}),
                Scope::Trash => json!({"trash": lib.trash().iter().map(|t| json!({
                    "id": t.id, "name": t.name, "kind": t.kind, "was": t.original.display().to_string(), "deleted": fg_library::ago(t.deleted)})).collect::<Vec<_>>()}),
                scope => {
                    let files = match scope {
                        Scope::Recents => lib.recents(),
                        Scope::Drafts => lib.drafts(Sort::Modified),
                        Scope::Project => lib.project_files(need(&p.project, "project")?, Sort::Modified)?,
                        Scope::Starred => lib.starred().0,
                        _ => lib.all_files(Sort::Modified),
                    };
                    json!({"files": files.iter().map(file_json).collect::<Vec<_>>()})
                }
            }
        }
        FilesAction::Open => unreachable!("open is answered by the backend"),
        FilesAction::Create => {
            let dir = dir_for(&lib, p.project.as_deref())?;
            let f = lib.create_file(&dir, p.name.as_deref())?;
            json!({"created": f.display().to_string()})
        }
        FilesAction::CreateProject => json!({"created": lib.create_project(need(&p.name, "name")?)?.display().to_string()}),
        FilesAction::Rename => match (path, &p.project) {
            (Some(path), _) => json!({"renamed": lib.rename_file(path, need(&p.name, "name")?)?.display().to_string()}),
            (None, Some(project)) => json!({"renamed": lib.rename_project(project, need(&p.name, "name")?)?.display().to_string()}),
            (None, None) => anyhow::bail!("pass \"path\" (a file) or \"project\""),
        },
        FilesAction::Duplicate => json!({"created": lib.duplicate_file(Path::new(need(&p.path, "path")?))?.display().to_string()}),
        FilesAction::Move => {
            let dir = dir_for(&lib, Some(need(&p.project, "project")?))?;
            json!({"moved": lib.move_file(Path::new(need(&p.path, "path")?), &dir)?.display().to_string()})
        }
        FilesAction::Trash => match (path, &p.project) {
            (Some(path), _) => json!({"trash_id": lib.trash_file(path)?}),
            (None, Some(project)) => match lib.delete_project(project)? {
                Some(id) => json!({"trash_id": id}),
                None => json!({"unlinked": project}),
            },
            (None, None) => anyhow::bail!("pass \"path\" (a file) or \"project\""),
        },
        FilesAction::Link => {
            let dir = Path::new(need(&p.path, "path")?);
            lib.link_folder(dir)?;
            let dir = dir.canonicalize()?;
            json!({"linked": dir.display().to_string(), "project": Location::Linked(dir).label()})
        }
        FilesAction::Restore => json!({"restored": lib.restore(need(&p.id, "id")?)?.display().to_string()}),
        FilesAction::Star => {
            let path = Path::new(need(&p.path, "path")?);
            let on = p.starred.unwrap_or(true);
            lib.set_starred(path, on)?;
            json!({"starred": on})
        }
    })
}
