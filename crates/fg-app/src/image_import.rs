//! Bringing images in: dropped files, Ctrl+Shift+K (file dialog) and pasted
//! images. Everything ends up as `create_image` commands.

use crate::editor::Editor;
use base64::Engine as _;
use gpui::{Context, PathPromptOptions};
use serde_json::{Value, json};
use std::path::PathBuf;

/// Placed images larger than this (longest side, page px) are scaled down.
const MAX_PLACED_SIDE: f64 = 2000.0;
/// Gap between several images placed at once.
const GAP: f64 = 20.0;

/// Image bytes and where they came from.
pub(crate) enum ImageInput {
    File(PathBuf),
    Bytes(Vec<u8>),
}

impl Editor {
    /// Places images side by side, the first centered on `at` (page
    /// coordinates; defaults to the center of the view), inside the frame
    /// under that point. One undo step for all of them.
    pub(crate) fn place_images(&mut self, inputs: Vec<ImageInput>, at: Option<kurbo::Point>, cx: &mut Context<Self>) {
        let at = at.unwrap_or_else(|| self.view_center());
        let parent = self.frame_at_point(at);
        let origin = self.engine.borrow().document().page_transform(parent).inverse() * at;
        let mut commands = vec![];
        let mut x = None;
        let mut skipped = vec![];
        for input in inputs {
            let (bytes, source) = match input {
                ImageInput::File(path) => match std::fs::read(&path) {
                    Ok(b) => (b, json!({"path": path.to_string_lossy()})),
                    Err(e) => {
                        skipped.push(format!("{}: {e}", path.display()));
                        continue;
                    }
                },
                ImageInput::Bytes(b) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(&b);
                    (b, json!({"data": data}))
                }
            };
            let (w, h) = match fg_model::ImageAsset::new(bytes) {
                Ok((_, a)) => (a.width as f64, a.height as f64),
                Err(e) => {
                    skipped.push(e);
                    continue;
                }
            };
            let scale = (MAX_PLACED_SIDE / w.max(h)).min(1.0);
            let (w, h) = ((w * scale).round().max(1.0), (h * scale).round().max(1.0));
            let left = *x.get_or_insert(origin.x - w / 2.0);
            let mut cmd = json!({"command": "create_image", "parent": parent.to_string(),
                "x": left.round(), "y": (origin.y - h / 2.0).round(), "width": w, "height": h});
            if let (Value::Object(c), Value::Object(s)) = (&mut cmd, source) {
                c.extend(s);
            }
            commands.push(cmd);
            x = Some(left + w + GAP);
        }
        if !skipped.is_empty() {
            self.set_status(format!("Skipped: {}", skipped.join("; ")));
        }
        if commands.is_empty() {
            return;
        }
        let label = if commands.len() == 1 { "Place image" } else { "Place images" };
        let Some(r) = self.run(json!({"command": "batch", "label": label, "commands": commands}), cx) else { return };
        let ids: Vec<fg_model::NodeId> = r["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["id"].as_str()?.parse().ok())
            .collect();
        self.engine.borrow_mut().select(ids);
    }

    /// Center of the visible canvas, in page coordinates.
    pub(crate) fn view_center(&self) -> kurbo::Point {
        let b = self.canvas_bounds.get();
        let (x, y) = self.camera.get().screen_to_page(f32::from(b.size.width) as f64 / 2.0, f32::from(b.size.height) as f64 / 2.0);
        kurbo::Point::new(x, y)
    }

    /// Opens the file dialog for images and hands the chosen paths to `then`.
    pub(crate) fn pick_image_files(
        &mut self,
        multiple: bool,
        then: impl FnOnce(&mut Editor, Vec<PathBuf>, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple, prompt: Some("Place image".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |editor, cx| {
                then(editor, paths, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ctrl+Shift+K: choose image files and place them at the center of the view.
    pub(crate) fn place_image_dialog(&mut self, cx: &mut Context<Self>) {
        self.pick_image_files(true, |editor, paths, cx| editor.place_images(paths.into_iter().map(ImageInput::File).collect(), None, cx), cx);
    }

    /// Images (or image files) on the clipboard, if any.
    pub(crate) fn clipboard_images(&self, cx: &mut Context<Self>) -> Vec<ImageInput> {
        let Some(item) = cx.read_from_clipboard() else { return vec![] };
        let mut out = vec![];
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(img) => out.push(ImageInput::Bytes(img.bytes.clone())),
                gpui::ClipboardEntry::ExternalPaths(paths) => {
                    out.extend(paths.paths().iter().filter(|p| is_image_path(p)).cloned().map(ImageInput::File));
                }
                gpui::ClipboardEntry::String(_) => {}
            }
        }
        out
    }

    /// Replaces paint `index` of `key` (fills/strokes) on `id` with an image chosen from disk.
    pub(crate) fn pick_image_paint(&mut self, id: fg_model::NodeId, key: &'static str, index: usize, cx: &mut Context<Self>) {
        self.pick_image_files(false, move |editor, paths, cx| {
            let Some(path) = paths.into_iter().next() else { return };
            let Some(r) = editor.run(json!({"command": "add_image", "path": path.to_string_lossy()}), cx) else { return };
            let Some(hash) = r["image_hash"].as_str().map(String::from) else { return };
            let paints = {
                let e = editor.engine.borrow();
                let Some(n) = e.document().get(id) else { return };
                let mut p = if key == "fills" { n.props.fills.clone() } else { n.props.strokes.clone() };
                let mut paint = fg_model::ImagePaint::new(hash);
                if let Some(old) = p.get(index) {
                    paint.opacity = old.opacity();
                    paint.visible = old.is_visible();
                    if let Some(prev) = old.image() {
                        paint.scale_mode = prev.scale_mode;
                    }
                }
                match p.get_mut(index) {
                    Some(slot) => *slot = fg_model::Paint::Image(paint),
                    None => p.push(fg_model::Paint::Image(paint)),
                }
                p
            };
            editor.run(json!({"command": "update_nodes", "updates": [{"id": id.to_string(), key: paints}]}), cx);
        }, cx);
    }
}

/// SVG markup on the clipboard (text that starts with `<svg`, or an XML prolog containing it).
pub(crate) fn looks_like_svg(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("<svg") || ((t.starts_with("<?xml") || t.starts_with("<!DOCTYPE svg")) && t.contains("<svg"))
}

pub(crate) fn is_svg_path(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

impl Editor {
    /// Imports SVG documents (markup or .svg files), side by side, the first
    /// centered on `at` (default: the view center) inside the frame under it.
    /// One undo step; the new frames get selected.
    pub(crate) fn import_svgs(&mut self, inputs: Vec<(String, Option<String>)>, at: Option<kurbo::Point>, cx: &mut Context<Self>) {
        let at = at.unwrap_or_else(|| self.view_center());
        let parent = self.frame_at_point(at);
        let origin = self.engine.borrow().document().page_transform(parent).inverse() * at;
        let mut commands = vec![];
        let mut x = None;
        for (svg, name) in inputs {
            let Some((w, h)) = fg_api::svg_size(&svg) else {
                self.set_status("Skipped: not a valid SVG".into());
                continue;
            };
            let left = *x.get_or_insert(origin.x - w / 2.0);
            let mut cmd = json!({"command": "import_svg", "svg": svg, "parent": parent.to_string(), "x": left.round(), "y": (origin.y - h / 2.0).round()});
            if let Some(n) = name {
                cmd["name"] = n.into();
            }
            commands.push(cmd);
            x = Some(left + w + GAP);
        }
        if commands.is_empty() {
            return;
        }
        let Some(r) = self.run(json!({"command": "batch", "label": "Import SVG", "commands": commands}), cx) else { return };
        let ids: Vec<fg_model::NodeId> = r["results"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str()?.parse().ok()).collect();
        self.engine.borrow_mut().select(ids);
    }

    /// Reads .svg files into (markup, name) pairs.
    pub(crate) fn read_svg_files(&mut self, paths: &[PathBuf]) -> Vec<(String, Option<String>)> {
        let mut out = vec![];
        for p in paths.iter().filter(|p| is_svg_path(p)) {
            match std::fs::read_to_string(p) {
                Ok(s) => out.push((s, p.file_stem().map(|s| s.to_string_lossy().to_string()))),
                Err(e) => self.set_status(format!("Skipped {}: {e}", p.display())),
            }
        }
        out
    }
}

pub(crate) fn is_image_path(p: &std::path::Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
}
