//! Recent files, the File menu and `save` for agents.

use crate::editor::Editor;
use fg_api::Response;
use std::path::{Path, PathBuf};

/// How many recent files are remembered.
pub(crate) const MAX_RECENT: usize = 10;

/// `$XDG_DATA_HOME/freegma/recent.json` (next to the recovery copies).
fn recent_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("freegma/recent.json"))
}

/// `path` moves to the front (most recent first), without duplicates, capped.
pub(crate) fn push_recent(list: &mut Vec<PathBuf>, path: &Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    list.retain(|p| *p != path);
    list.insert(0, path);
    list.truncate(MAX_RECENT);
}

fn read_list(file: &Path) -> Vec<PathBuf> {
    let Ok(bytes) = std::fs::read(file) else { return vec![] };
    let mut list: Vec<PathBuf> = serde_json::from_slice::<Vec<String>>(&bytes).map(|v| v.into_iter().map(PathBuf::from).collect()).unwrap_or_default();
    list.truncate(MAX_RECENT);
    list
}

fn write_list(file: &Path, list: &[PathBuf]) {
    let names: Vec<String> = list.iter().map(|p| p.to_string_lossy().to_string()).collect();
    let r = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(file, serde_json::to_vec_pretty(&names).unwrap_or_default()));
    if let Err(e) = r {
        eprintln!("couldn't write {}: {e}", file.display());
    }
}

/// The saved list, without files that no longer exist.
pub(crate) fn load_recent() -> Vec<PathBuf> {
    recent_file().map(|f| read_list(&f)).unwrap_or_default().into_iter().filter(|p| p.exists()).collect()
}

impl Editor {
    /// Records a file that was just opened or saved.
    pub(crate) fn remember_file(&mut self, path: &Path) {
        if self.recent.is_empty() {
            self.recent = load_recent();
        }
        push_recent(&mut self.recent, path);
        if let Some(f) = recent_file() {
            write_list(&f, &self.recent);
        }
    }

    /// Drops a recent file that couldn't be opened.
    pub(crate) fn forget_file(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        if let Some(f) = recent_file() {
            write_list(&f, &self.recent);
        }
    }

    /// `save` command from an agent: writes to the document's file, or to
    /// `path` (which then becomes its file, like Save As).
    pub(crate) fn save_for_agent(&mut self, path: Option<String>) -> Result<Response, String> {
        let target = match (path, self.path.clone()) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(p)) => p,
            (None, None) => return Err("this document has no file yet (it's untitled): pass a \"path\" to save to".into()),
        };
        let old_rec = crate::file_ops::recovery_path(self.path.as_deref());
        if !self.write_to(&target) {
            let why = self.status.as_ref().map(|s| s.0.clone()).unwrap_or_else(|| "save failed".into());
            return Err(why);
        }
        if self.path.as_deref() != Some(target.as_path()) {
            if let Some(old) = old_rec {
                std::fs::remove_file(old).ok();
            }
            self.path = Some(target.clone());
        }
        Ok(Response::Json(serde_json::json!({"saved": target.display().to_string()})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_list_moves_to_front_dedups_and_caps() {
        let mut list = vec![];
        for i in 0..12 {
            push_recent(&mut list, Path::new(&format!("/tmp/f{i}.fgm")));
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], Path::new("/tmp/f11.fgm"));
        assert_eq!(list[MAX_RECENT - 1], Path::new("/tmp/f2.fgm"));
        push_recent(&mut list, Path::new("/tmp/f5.fgm"));
        assert_eq!(list[0], Path::new("/tmp/f5.fgm"));
        assert_eq!(list.iter().filter(|p| *p == Path::new("/tmp/f5.fgm")).count(), 1);
        assert_eq!(list.len(), MAX_RECENT);
    }

    #[test]
    fn recent_list_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("fg-recent-test-{}", std::process::id()));
        let file = dir.join("recent.json");
        let list = vec![PathBuf::from("/a/b.fgm"), PathBuf::from("/c.fgm")];
        write_list(&file, &list);
        assert_eq!(read_list(&file), list);
        std::fs::remove_dir_all(dir).ok();
        assert!(read_list(&file).is_empty());
    }
}
