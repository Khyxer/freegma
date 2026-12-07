//! Recent files (from the file library, shared with the file browser), the
//! File menu and `save` for agents.

use crate::editor::Editor;
use fg_api::Response;
use std::path::{Path, PathBuf};

/// How many recent files the File menu shows.
pub(crate) const MAX_RECENT: usize = 10;

/// Recently opened files that still exist, newest first.
pub(crate) fn load_recent() -> Vec<PathBuf> {
    fg_library::Library::open_default().map(|l| l.recents().into_iter().take(MAX_RECENT).map(|f| f.path).collect()).unwrap_or_default()
}

impl Editor {
    /// Records a file that was just opened or saved.
    pub(crate) fn remember_file(&mut self, path: &Path) {
        if let Ok(mut lib) = fg_library::Library::open_default() {
            lib.record_open(path).ok();
        }
        self.recent = load_recent();
    }

    /// `save` command from an agent: writes to the document's file, or to
    /// `path` (which then becomes its file, like Save As).
    pub(crate) fn save_for_agent(&mut self, path: Option<String>, cx: &mut gpui::Context<Self>) -> Result<Response, String> {
        let target = match (path, self.path.clone()) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(p)) => p,
            (None, None) => return Err("this document has no file yet (it's untitled): pass a \"path\" to save to".into()),
        };
        let old_rec = crate::file_ops::recovery_path(self.path.as_deref());
        if !self.write_to(&target, cx) {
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
