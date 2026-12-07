//! File workflow: new, open, save, save as, the unsaved-changes prompt,
//! recovery copies (autosaved while there are unsaved changes) and PNG export.

use crate::editor::Editor;
use crate::theme::*;
use crate::widgets::{header, icon_button};
use fg_model::{ExportConstraintType, Document, ExportConstraint, ExportFormat, ExportSetting, NodeId, NodeKind};
use gpui::{Context, PathPromptOptions, PromptLevel, SharedString, Window, div, prelude::*, px, rgb};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often unsaved changes are copied to the recovery file.
const RECOVERY_INTERVAL: Duration = Duration::from_secs(20);
/// Autosave check period; a library file saves after a tick without edits.
const AUTOSAVE_TICK: Duration = Duration::from_secs(1);
/// Export scales offered in the panel (like Figma's presets).
pub(crate) const EXPORT_SCALES: [f64; 6] = [0.5, 1.0, 1.5, 2.0, 3.0, 4.0];
/// Longest side of an exported image.
const EXPORT_MAX: u32 = 16384;

type Then = Box<dyn FnOnce(&mut Editor, &mut Context<Editor>)>;

/// Where the recovery copy of a document lives: one file per document path
/// (or one for untitled documents) under `$XDG_DATA_HOME/freegma/recovery`.
pub(crate) fn recovery_path(path: Option<&Path>) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let name = match path {
        Some(p) => {
            use std::hash::{Hash, Hasher};
            let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
            let mut h = std::collections::hash_map::DefaultHasher::new();
            abs.hash(&mut h);
            let stem = p.file_stem().map_or("document".into(), |s| s.to_string_lossy().to_string());
            format!("{stem}-{:016x}.fgm", h.finish())
        }
        None => "untitled.fgm".into(),
    };
    Some(base.join("freegma/recovery").join(name))
}

/// A recovery copy newer than the file itself (or of a file that doesn't
/// exist), if there is one: unsaved work from a session that didn't end well.
pub(crate) fn pending_recovery(path: Option<&Path>) -> Option<(PathBuf, std::time::SystemTime)> {
    let rec = recovery_path(path)?;
    let rec_time = std::fs::metadata(&rec).and_then(|m| m.modified()).ok()?;
    let file_time = path.and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    (file_time.is_none_or(|t| rec_time > t)).then_some((rec, rec_time))
}

fn file_name(path: &Option<PathBuf>) -> String {
    path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".to_string(), |s| s.to_string_lossy().to_string())
}

/// A name that's safe as a file name.
fn safe_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() { "export".into() } else { s }
}

fn scale_label(s: f64) -> String {
    format!("{}x", crate::editor::fmt(s))
}

impl Editor {
    pub(crate) fn is_dirty(&self) -> bool {
        self.engine.borrow().document().version() != self.saved_version
    }

    /// Starts the timer that copies unsaved changes to the recovery file.
    pub(crate) fn start_recovery_timer(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECOVERY_INTERVAL).await;
                if this.update(cx, |e, cx| e.write_recovery(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Writes the recovery copy if there are changes it doesn't have yet. The
    /// document is serialized here (a snapshot); the disk write happens off
    /// the UI thread.
    fn write_recovery(&mut self, cx: &mut Context<Self>) {
        let version = self.engine.borrow().document().version();
        if !self.is_dirty() || self.recovery_version == Some(version) {
            return;
        }
        let Some(rec) = recovery_path(self.path.as_deref()) else { return };
        self.recovery_version = Some(version);
        let doc = self.engine.borrow().document().clone();
        cx.background_spawn(async move {
            let bytes = doc.to_bytes();
            let tmp = rec.with_extension("fgm.tmp");
            let r = std::fs::create_dir_all(rec.parent().expect("has parent"))
                .and_then(|_| std::fs::write(&tmp, bytes))
                .and_then(|_| std::fs::rename(&tmp, &rec));
            if let Err(e) = r {
                eprintln!("couldn't write recovery file {}: {e}", rec.display());
            }
        })
        .detach();
    }

    /// Deletes the recovery copy of the current document (saved or discarded).
    pub(crate) fn drop_recovery(&mut self) {
        if let Some(rec) = recovery_path(self.path.as_deref()) {
            std::fs::remove_file(rec).ok();
        }
        self.recovery_version = None;
    }

    /// Replaces the open document (a new one or an opened file).
    pub(crate) fn load_document(&mut self, doc: Document, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.text_edit = None;
        self.pen = None;
        self.vector_edit = None;
        self.fields.clear();
        self.collapsed.clear();
        self.collapse_gen += 1;
        self.layer_rows_key = None;
        self.asset_thumbs.clear();
        self.saved_version = doc.version();
        *self.engine.borrow_mut() = fg_api::Engine::new(doc);
        self.tiles.borrow_mut().forget_document();
        self.path = path;
        self.recovery_version = None;
        self.needs_fit = true;
        cx.notify();
    }

    /// Ctrl+W: closes this tab, after saving (library files) or asking.
    pub(crate) fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.autosave && self.is_dirty() && let Some(path) = self.path.clone() {
            self.write_to(&path, cx);
        }
        self.confirm_discard(window, cx, Box::new(|_, cx| cx.emit(crate::editor::EditorEvent::CloseTab)));
    }

    /// Saves library files on their own, once edits pause (checked every
    /// second; serialization and writing happen off the UI thread).
    pub(crate) fn start_autosave_timer(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSAVE_TICK).await;
                if this.update(cx, |e, cx| e.autosave_tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn autosave_tick(&mut self, cx: &mut Context<Self>) {
        let version = self.engine.borrow().document().version();
        let idle = version == self.autosave_seen;
        self.autosave_seen = version;
        if !self.autosave || !self.is_dirty() || !idle || self.drag.is_some() {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        let doc = self.engine.borrow().document().clone();
        self.saved_version = version;
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let d = doc.clone();
            let r = cx.background_spawn(async move { fg_api::save_document(&d, &target) }).await;
            this.update(cx, |e, cx| match r {
                Ok(()) => {
                    if e.path.as_deref() == Some(path.as_path()) {
                        e.drop_recovery();
                    }
                    cx.emit(crate::editor::EditorEvent::Saved { path, doc });
                    cx.notify();
                }
                Err(err) => {
                    // Try again on the next tick.
                    e.saved_version = u64::MAX;
                    e.set_status(format!("Autosave failed: {err}"));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Loads the recovery copy of the current document if it's newer than the file.
    pub(crate) fn recover_if_pending(&mut self, cx: &mut Context<Self>) {
        let Some((rec, time)) = pending_recovery(self.path.as_deref()) else { return };
        match std::fs::read(&rec).map_err(|e| e.to_string()).and_then(|b| Document::from_bytes(&b, 1).map_err(|e| e.to_string())) {
            Ok(doc) => {
                let path = self.path.clone();
                self.load_document(doc, path, cx);
                // Unsaved until the user saves (or discards when closing).
                self.saved_version = u64::MAX;
                let ago = time.elapsed().map(|d| d.as_secs() / 60).unwrap_or(0);
                self.set_status(format!("Recovered unsaved changes from {ago} min ago. Ctrl+S keeps them."));
            }
            Err(e) => eprintln!("unreadable recovery file {}: {e}", rec.display()),
        }
    }

    /// Ctrl+S. Without a file yet, asks where (like Save As).
    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        self.save_then(None, cx);
    }

    fn save_then(&mut self, then: Option<Then>, cx: &mut Context<Self>) {
        match self.path.clone() {
            Some(path) => {
                if self.write_to(&path, cx) && let Some(then) = then {
                    then(self, cx);
                }
            }
            None => self.save_as_then(then, cx),
        }
    }

    /// Ctrl+Shift+S.
    pub(crate) fn save_as(&mut self, cx: &mut Context<Self>) {
        self.save_as_then(None, cx);
    }

    fn save_as_then(&mut self, then: Option<Then>, cx: &mut Context<Self>) {
        let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
        let name = self.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled.fgm".to_string(), |s| s.to_string_lossy().to_string());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = rx.await else { return };
            if path.extension().is_none() {
                path.set_extension("fgm");
            }
            this.update(cx, |e, cx| {
                // The old path's recovery copy is obsolete once saved elsewhere.
                let old_rec = recovery_path(e.path.as_deref());
                if e.write_to(&path, cx) {
                    if let Some(old) = old_rec {
                        std::fs::remove_file(old).ok();
                    }
                    e.path = Some(path);
                    if let Some(then) = then {
                        then(e, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes the document to `path`; true on success.
    pub(crate) fn write_to(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let bytes = self.engine.borrow().document().to_bytes();
        // Write next to the file, then rename: a crash mid-write never leaves a broken file.
        let tmp = path.with_extension("fgm.saving");
        match std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)) {
            Ok(()) => {
                // The recovery copy belongs to the path being saved, which may be new.
                let old = self.path.replace(path.to_path_buf());
                self.drop_recovery();
                self.path = old;
                self.saved_version = self.engine.borrow().document().version();
                self.remember_file(path);
                if !self.autosave {
                    self.set_status(format!("Saved {}", path.display()));
                }
                let doc = self.engine.borrow().document().clone();
                cx.emit(crate::editor::EditorEvent::Saved { path: path.to_path_buf(), doc });
                true
            }
            Err(e) => {
                std::fs::remove_file(&tmp).ok();
                self.set_status(format!("Save failed: {e}"));
                false
            }
        }
    }

    /// Runs `then` if there are no unsaved changes, or after asking: Save
    /// (then continue), Don't Save (drop them and continue) or Cancel.
    pub(crate) fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>, then: Then) {
        if !self.is_dirty() {
            return then(self, cx);
        }
        let msg = format!("Save changes to {}?", file_name(&self.path));
        let rx = window.prompt(PromptLevel::Warning, &msg, Some("Your changes will be lost if you don't save them."), &["Save", "Don't Save", "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            this.update(cx, |e, cx| match answer {
                0 => e.save_then(Some(then), cx),
                1 => {
                    e.drop_recovery();
                    then(e, cx);
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    // ---- Export -------------------------------------------------------------------

    /// What an export would render: the selection, or the page when nothing is selected.
    fn export_targets(&self) -> Vec<(NodeId, String)> {
        let e = self.engine.borrow();
        let doc = e.document();
        let ids: Vec<NodeId> = if e.selection().is_empty() { vec![e.current_page()] } else { e.selection().to_vec() };
        ids.into_iter().filter_map(|id| doc.get(id).map(|n| (id, safe_name(&n.props.name)))).collect()
    }

    /// Renders `targets` to PNG off the UI thread. Pages get their background;
    /// layers are transparent where nothing is painted.
    fn render_pngs(
        &mut self,
        targets: Vec<(NodeId, String)>,
        then: impl FnOnce(&mut Editor, Vec<(String, Vec<u8>)>, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (doc, page) = {
            let e = self.engine.borrow();
            (e.document().clone(), e.current_page())
        };
        let scale = self.export_scale;
        let task = cx.background_spawn(async move {
            let mut out = vec![];
            for (id, name) in targets {
                let bg = doc.get(id).filter(|n| n.kind == NodeKind::Page).map(|_| fg_api::page_background(&doc, page));
                match fg_render::cpu::export_png(&doc, id, scale, EXPORT_MAX, bg) {
                    Ok(x) => out.push((name, x.png)),
                    Err(e) => return Err(format!("{name}: {e}")),
                }
            }
            Ok(out)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |e, cx| {
                match result {
                    Ok(pngs) => then(e, pngs, cx),
                    Err(err) => e.set_status(format!("Export failed: {err}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The exports a layer has: its export settings, or the panel's current format and scale.
    fn export_jobs(&self) -> Vec<(NodeId, String, ExportSetting)> {
        let e = self.engine.borrow();
        let doc = e.document();
        let adhoc = self.adhoc_setting();
        let ids: Vec<NodeId> = if e.selection().is_empty() { vec![e.current_page()] } else { e.selection().to_vec() };
        let mut jobs = Vec::new();
        for id in ids {
            let Some(n) = doc.get(id) else { continue };
            if n.props.export_settings.is_empty() {
                jobs.push((id, n.props.name.clone(), adhoc.clone()));
            } else {
                jobs.extend(n.props.export_settings.iter().map(|s| (id, n.props.name.clone(), s.clone())));
            }
        }
        jobs
    }

    /// The panel's own format and scale, used by layers without export settings.
    fn adhoc_setting(&self) -> ExportSetting {
        ExportSetting {
            suffix: auto_suffix(self.export_format, self.export_scale),
            format: self.export_format,
            constraint: ExportConstraint { kind: ExportConstraintType::Scale, value: self.export_scale },
        }
    }

    /// Renders `jobs` off the UI thread. Pages get their background; layers are
    /// transparent where nothing is painted. Yields (file name, bytes).
    fn render_exports(
        &mut self,
        jobs: Vec<(NodeId, String, ExportSetting)>,
        then: impl FnOnce(&mut Editor, Vec<(String, Vec<u8>)>, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (doc, page) = {
            let e = self.engine.borrow();
            (e.document().clone(), e.current_page())
        };
        let task = cx.background_spawn(async move {
            let mut out = vec![];
            for (id, name, setting) in jobs {
                let bg = doc.get(id).filter(|n| n.kind == NodeKind::Page).map(|_| fg_api::page_background(&doc, page));
                let size = doc.page_bounds(id).map_or((100.0, 100.0), |b| (b.width(), b.height()));
                let scale = setting.scale_for(size.0, size.1);
                match fg_render::export::export_file(&doc, id, setting.format, scale, EXPORT_MAX, bg) {
                    Ok(x) => out.push((setting.file_name(&name), x.bytes)),
                    Err(e) => return Err(format!("{name}: {e}")),
                }
            }
            Ok(out)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |e, cx| {
                match result {
                    Ok(files) => then(e, files, cx),
                    Err(err) => e.set_status(format!("Export failed: {err}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ctrl+Shift+E / the Export button: one export asks for a file name,
    /// several ask for a folder (files named after the layers + suffix).
    pub(crate) fn export_selection(&mut self, cx: &mut Context<Self>) {
        let jobs = self.export_jobs();
        if jobs.is_empty() {
            return;
        }
        let dir = self.export_dir.clone().or_else(|| self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf))).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
        if let [(_, name, setting)] = jobs.as_slice() {
            let ext = setting.format.ext();
            let rx = cx.prompt_for_new_path(&dir, Some(&setting.file_name(name)));
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(mut path))) = rx.await else { return };
                if path.extension().is_none() {
                    path.set_extension(ext);
                }
                this.update(cx, |e, cx| {
                    e.export_dir = path.parent().map(Path::to_path_buf);
                    e.render_exports(jobs, move |e, files, _| {
                        let Some((_, bytes)) = files.into_iter().next() else { return };
                        match std::fs::write(&path, bytes) {
                            Ok(()) => e.set_status(format!("Exported {}", path.display())),
                            Err(err) => e.set_status(format!("Export failed: {err}")),
                        }
                    }, cx);
                })
                .ok();
            })
            .detach();
        } else {
            let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Export to folder".into()) });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = rx.await else { return };
                let Some(folder) = paths.into_iter().next() else { return };
                this.update(cx, |e, cx| {
                    e.export_dir = Some(folder.clone());
                    e.render_exports(jobs, move |e, files, _| {
                        let mut used = std::collections::HashSet::new();
                        let count = files.len();
                        for (name, bytes) in files {
                            let mut file = name.clone();
                            let mut n = 2;
                            while !used.insert(file.clone()) {
                                let (stem, ext) = name.rsplit_once('.').unwrap_or((name.as_str(), ""));
                                file = format!("{stem} {n}.{ext}");
                                n += 1;
                            }
                            if let Err(err) = std::fs::write(folder.join(&file), bytes) {
                                return e.set_status(format!("Export failed: {err}"));
                            }
                        }
                        e.set_status(format!("Exported {count} files to {}", folder.display()));
                    }, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Ctrl+Shift+C: the selection (first layer) as a PNG on the clipboard.
    pub(crate) fn copy_as_png(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.export_targets().into_iter().next() else { return };
        self.render_pngs(vec![target], |e, pngs, cx| {
            let Some((name, png)) = pngs.into_iter().next() else { return };
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
            cx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(image)] });
            e.set_status(format!("Copied {name} as PNG"));
        }, cx);
    }

    /// Writes `list` as the export settings of every selected layer.
    fn set_export_settings(&mut self, list: Vec<ExportSetting>, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.engine.borrow().selection().iter().map(|id| id.to_string()).collect();
        if ids.is_empty() {
            return;
        }
        let updates: Vec<serde_json::Value> = ids.iter().map(|id| serde_json::json!({"id": id, "export_settings": list})).collect();
        self.run(serde_json::json!({"command": "update_nodes", "updates": updates}), cx);
    }

    /// One row of the Export section: size, format and (for saved settings) a remove button.
    fn export_row(&mut self, index: Option<usize>, setting: ExportSetting, list: Vec<ExportSetting>, cx: &mut Context<Self>) -> gpui::Div {
        let key = index.map_or("adhoc".to_string(), |i| i.to_string());
        let raster = setting.format.is_raster();
        let trigger = |label: SharedString| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(3.))
                .bg(rgb(BG_FIELD))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .child(div().text_color(rgb(TEXT)).child(label))
                .child(div().text_color(rgb(TEXT_MUTED)).child("▾"))
        };
        let scale_label_text: SharedString = match setting.constraint.kind {
            ExportConstraintType::Scale => scale_label(setting.constraint.value),
            ExportConstraintType::Width => format!("{}w", setting.constraint.value),
            ExportConstraintType::Height => format!("{}h", setting.constraint.value),
        }
        .into();
        // Edits go to the saved list, or to the panel's own state.
        let edit = move |this: &mut Editor, f: Box<dyn Fn(&mut ExportSetting)>, cx: &mut Context<Editor>| match index {
            Some(i) => {
                let mut list = list.clone();
                if let Some(s) = list.get_mut(i) {
                    f(s);
                }
                this.set_export_settings(list, cx);
            }
            None => {
                let mut s = this.adhoc_setting();
                f(&mut s);
                this.export_format = s.format;
                this.export_scale = s.constraint.value;
            }
        };
        let edit = std::rc::Rc::new(edit);
        let scale = if raster {
            let selected = EXPORT_SCALES.iter().position(|s| setting.constraint.kind == ExportConstraintType::Scale && *s == setting.constraint.value);
            let options = EXPORT_SCALES.iter().map(|s| SharedString::from(scale_label(*s))).collect();
            let edit = edit.clone();
            let old = setting.clone();
            self.dropdown(&format!("export-scale-{key}"), trigger(scale_label_text), options, selected, move |this, i, cx| {
                let old = old.clone();
                edit(this, Box::new(move |s| {
                    let was_auto = old.suffix == auto_suffix(old.format, old.constraint.value) && old.constraint.kind == ExportConstraintType::Scale;
                    s.constraint = ExportConstraint { kind: ExportConstraintType::Scale, value: EXPORT_SCALES[i] };
                    if was_auto || old.suffix.is_empty() {
                        s.suffix = auto_suffix(s.format, EXPORT_SCALES[i]);
                    }
                }), cx);
            }, cx)
        } else {
            div().child(div().h(px(24.)).flex().items_center().px(px(6.)).text_color(rgb(TEXT_MUTED)).child("Vector"))
        };
        let formats = ExportFormat::ALL;
        let selected = formats.iter().position(|f| *f == setting.format);
        let options = formats.iter().map(|f| SharedString::from(f.label())).collect();
        let old = setting.clone();
        let format = self.dropdown(&format!("export-fmt-{key}"), trigger(setting.format.label().into()), options, selected, move |this, i, cx| {
            let old = old.clone();
            edit(this, Box::new(move |s| {
                let was_auto = old.suffix == auto_suffix(old.format, old.constraint.value);
                s.format = formats[i];
                if was_auto {
                    s.suffix = auto_suffix(s.format, s.constraint.value);
                }
            }), cx);
        }, cx);
        let mut row = div().flex().items_center().gap(px(8.)).child(scale.w(px(72.))).child(format.w(px(72.)));
        if let Some(i) = index {
            let remove = icon_button(format!("export-rm-{i}"), "−").on_click(cx.listener(move |this, _, _, cx| {
                let mut list = this.engine.borrow().selection().first().and_then(|id| this.engine.borrow().document().get(*id).map(|n| n.props.export_settings.clone())).unwrap_or_default();
                if i < list.len() {
                    list.remove(i);
                }
                this.set_export_settings(list, cx);
            }));
            row = row.child(div().flex_1()).child(remove);
        }
        row
    }

    /// Export section of the properties panel: the selected layer's export
    /// settings (add, edit, remove) and the export button.
    pub(crate) fn export_section(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let jobs = self.export_jobs();
        let layer_selected = !self.engine.borrow().selection().is_empty();
        let saved: Vec<ExportSetting> = {
            let e = self.engine.borrow();
            e.selection().first().and_then(|id| e.document().get(*id)).map(|n| n.props.export_settings.clone()).unwrap_or_default()
        };
        let label: SharedString = match jobs.as_slice() {
            [(_, name, _)] => format!("Export {name}").into(),
            many => format!("Export {} files", many.len()).into(),
        };
        let mut head = header("Export");
        if layer_selected {
            let add = icon_button("add-export", "+").on_click(cx.listener(|this, _, _, cx| {
                let mut list = {
                    let e = this.engine.borrow();
                    e.selection().first().and_then(|id| e.document().get(*id)).map(|n| n.props.export_settings.clone()).unwrap_or_default()
                };
                let next = if list.is_empty() { this.adhoc_setting() } else { ExportSetting { suffix: "@2x".into(), constraint: ExportConstraint { kind: ExportConstraintType::Scale, value: 2.0 }, ..Default::default() } };
                list.push(next);
                this.set_export_settings(list, cx);
            }));
            head = head.child(add);
        }
        let mut s = div().flex().flex_col().gap(px(8.)).px(px(16.)).py(px(12.)).border_b_1().border_color(rgb(BORDER)).child(head);
        if saved.is_empty() {
            let row = self.export_row(None, self.adhoc_setting(), Vec::new(), cx);
            s = s.child(row);
        } else {
            for (i, setting) in saved.iter().enumerate() {
                let row = self.export_row(Some(i), setting.clone(), saved.clone(), cx);
                s = s.child(row);
            }
        }
        let button = div()
            .id("export-button")
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.))
            .rounded(px(3.))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .cursor_pointer()
            .overflow_hidden()
            .child(label)
            .on_click(cx.listener(|e, _, _, cx| e.export_selection(cx)));
        s.child(button)
    }
}

/// File name suffix a size gets by default ("@2x"); none at 1x or for vector formats.
fn auto_suffix(format: ExportFormat, scale: f64) -> String {
    if format.is_raster() && scale != 1.0 { format!("@{}", scale_label(scale)) } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_paths_and_names() {
        let a = recovery_path(Some(Path::new("/tmp/a/design.fgm"))).unwrap();
        let b = recovery_path(Some(Path::new("/tmp/b/design.fgm"))).unwrap();
        assert_ne!(a, b, "same name in different folders");
        assert!(a.to_string_lossy().contains("freegma/recovery/design-"));
        assert!(recovery_path(None).unwrap().ends_with("freegma/recovery/untitled.fgm"));
        assert_eq!(safe_name("a/b: c?"), "a_b_ c_");
        assert_eq!(safe_name("  ..  "), "export");
        assert_eq!(scale_label(1.5), "1.5x");
    }
}
