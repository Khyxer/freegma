//! Editor actions: everything a shortcut, the context menu (and later a
//! command palette or menu bar) can trigger. Each action has one label, one
//! key binding and one implementation, so they never drift apart.

use crate::editor::Editor;
use fg_model::{NodeId, NodeKind};
use gpui::{Context, Window};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    CopyAsPng,
    Duplicate,
    Delete,
    SelectAll,
    Group,
    Ungroup,
    FrameSelection,
    AddAutoLayout,
    CreateComponent,
    DetachInstance,
    Flatten,
    UseAsMask,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
    ToggleVisible,
    ToggleLocked,
    Rename,
    AlignLeft,
    AlignHCenter,
    AlignRight,
    AlignTop,
    AlignVCenter,
    AlignBottom,
    DistributeH,
    DistributeV,
    ZoomToFit,
    ZoomToSelection,
    Zoom100,
    ToggleLayoutGrids,
    ToggleRulers,
    ZoomIn,
    ZoomOut,
    New,
    Open,
    Save,
    SaveAs,
    Export,
    PlaceImage,
    RenamePage(NodeId),
    DeletePage(NodeId),
    DuplicatePage(NodeId),
    /// Index into the recent files list.
    OpenRecent(usize),
    CloseTab,
    NextTab,
    PrevTab,
    GoHome,
    NewWindow,
}

/// A key binding: modifiers plus the key name GPUI reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Keys {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: &'static str,
}

const fn k(ctrl: bool, shift: bool, alt: bool, key: &'static str) -> Option<Keys> {
    Some(Keys { ctrl, shift, alt, key })
}

impl Action {
    /// Actions without parameters (the ones a key can trigger).
    pub const ALL: [Action; 49] = [
        Action::Undo,
        Action::Redo,
        Action::Copy,
        Action::Cut,
        Action::Paste,
        Action::CopyAsPng,
        Action::Duplicate,
        Action::Delete,
        Action::SelectAll,
        Action::Group,
        Action::Ungroup,
        Action::FrameSelection,
        Action::AddAutoLayout,
        Action::CreateComponent,
        Action::DetachInstance,
        Action::Flatten,
        Action::UseAsMask,
        Action::BringToFront,
        Action::BringForward,
        Action::SendBackward,
        Action::SendToBack,
        Action::ToggleVisible,
        Action::ToggleLocked,
        Action::Rename,
        Action::AlignLeft,
        Action::AlignHCenter,
        Action::AlignRight,
        Action::AlignTop,
        Action::AlignVCenter,
        Action::AlignBottom,
        Action::DistributeH,
        Action::DistributeV,
        Action::ZoomToFit,
        Action::ZoomToSelection,
        Action::Zoom100,
        Action::ToggleLayoutGrids,
        Action::ToggleRulers,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::New,
        Action::Open,
        Action::Save,
        Action::SaveAs,
        Action::Export,
        Action::NewWindow,
        Action::CloseTab,
        Action::NextTab,
        Action::PrevTab,
        Action::PlaceImage,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::Undo => "Undo",
            Action::Redo => "Redo",
            Action::Copy => "Copy",
            Action::Cut => "Cut",
            Action::Paste => "Paste",
            Action::CopyAsPng => "Copy as PNG",
            Action::Duplicate => "Duplicate",
            Action::Delete => "Delete",
            Action::SelectAll => "Select all",
            Action::Group => "Group selection",
            Action::Ungroup => "Ungroup",
            Action::FrameSelection => "Frame selection",
            Action::AddAutoLayout => "Add auto layout",
            Action::CreateComponent => "Create component",
            Action::DetachInstance => "Detach instance",
            Action::Flatten => "Flatten",
            Action::UseAsMask => "Use as mask",
            Action::BringToFront => "Bring to front",
            Action::BringForward => "Bring forward",
            Action::SendBackward => "Send backward",
            Action::SendToBack => "Send to back",
            Action::ToggleVisible => "Show/Hide",
            Action::ToggleLocked => "Lock/Unlock",
            Action::Rename => "Rename",
            Action::AlignLeft => "Align left",
            Action::AlignHCenter => "Align horizontal centers",
            Action::AlignRight => "Align right",
            Action::AlignTop => "Align top",
            Action::AlignVCenter => "Align vertical centers",
            Action::AlignBottom => "Align bottom",
            Action::DistributeH => "Distribute horizontal spacing",
            Action::DistributeV => "Distribute vertical spacing",
            Action::ZoomToFit => "Zoom to fit",
            Action::ZoomToSelection => "Zoom to selection",
            Action::Zoom100 => "Zoom to 100%",
            Action::ToggleLayoutGrids => "Show layout grids",
            Action::ToggleRulers => "Show rulers",
            Action::ZoomIn => "Zoom in",
            Action::ZoomOut => "Zoom out",
            Action::New => "New file",
            Action::Open => "Open…",
            Action::Save => "Save",
            Action::SaveAs => "Save as…",
            Action::Export => "Export…",
            Action::PlaceImage => "Place image…",
            Action::RenamePage(_) => "Rename page",
            Action::DeletePage(_) => "Delete page",
            Action::DuplicatePage(_) => "Duplicate page",
            Action::OpenRecent(_) => "Open recent",
            Action::CloseTab => "Close tab",
            Action::NextTab => "Next tab",
            Action::PrevTab => "Previous tab",
            Action::GoHome => "Go to file browser",
            Action::NewWindow => "New window",
        }
    }

    /// The key binding (Figma's where it has one). Plain keys (tools, arrows,
    /// Enter, Escape) are handled by the canvas, not here.
    pub fn keys(self) -> Option<Keys> {
        match self {
            Action::Undo => k(true, false, false, "z"),
            Action::Redo => k(true, true, false, "z"),
            Action::Copy => k(true, false, false, "c"),
            Action::Cut => k(true, false, false, "x"),
            Action::Paste => k(true, false, false, "v"),
            Action::CopyAsPng => k(true, true, false, "c"),
            Action::Duplicate => k(true, false, false, "d"),
            Action::Delete => k(false, false, false, "delete"),
            Action::SelectAll => k(true, false, false, "a"),
            Action::Group => k(true, false, false, "g"),
            Action::Ungroup => k(true, true, false, "g"),
            Action::FrameSelection => k(true, false, true, "g"),
            Action::AddAutoLayout => k(false, true, false, "a"),
            Action::CreateComponent => k(true, false, true, "k"),
            Action::DetachInstance => k(true, false, true, "b"),
            Action::Flatten => k(true, false, false, "e"),
            Action::UseAsMask => k(true, false, true, "m"),
            Action::BringToFront => k(true, true, false, "]"),
            Action::BringForward => k(true, false, false, "]"),
            Action::SendBackward => k(true, false, false, "["),
            Action::SendToBack => k(true, true, false, "["),
            Action::ToggleVisible => k(true, true, false, "h"),
            Action::ToggleLocked => k(true, true, false, "l"),
            Action::Rename => k(true, false, false, "r"),
            Action::AlignLeft => k(false, false, true, "a"),
            Action::AlignHCenter => k(false, false, true, "h"),
            Action::AlignRight => k(false, false, true, "d"),
            Action::AlignTop => k(false, false, true, "w"),
            Action::AlignVCenter => k(false, false, true, "v"),
            Action::AlignBottom => k(false, false, true, "s"),
            Action::DistributeH => k(false, true, true, "h"),
            Action::DistributeV => k(false, true, true, "v"),
            Action::ZoomToFit => k(false, true, false, "1"),
            Action::ZoomToSelection => k(false, true, false, "2"),
            Action::Zoom100 => k(false, true, false, "0"),
            Action::ToggleLayoutGrids => k(true, true, false, "4"),
            Action::ToggleRulers => k(false, true, false, "r"),
            Action::ZoomIn => k(true, false, false, "="),
            Action::ZoomOut => k(true, false, false, "-"),
            Action::New => k(true, false, false, "n"),
            Action::Open => k(true, false, false, "o"),
            Action::Save => k(true, false, false, "s"),
            Action::SaveAs => k(true, true, false, "s"),
            Action::Export => k(true, true, false, "e"),
            Action::PlaceImage => k(true, true, false, "k"),
            Action::RenamePage(_) | Action::DeletePage(_) | Action::DuplicatePage(_) | Action::OpenRecent(_) | Action::GoHome => None,
            Action::CloseTab => k(true, false, false, "w"),
            Action::NewWindow => k(true, true, false, "n"),
            Action::NextTab => k(true, false, false, "tab"),
            Action::PrevTab => k(true, true, false, "tab"),
        }
    }

    /// The action bound to a keystroke, if any. Backspace also deletes, and
    /// Ctrl+Y / Ctrl++ are accepted as alternatives.
    pub fn from_keys(key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Action> {
        let key = match key {
            "backspace" => "delete",
            "+" => "=",
            k => k,
        };
        if ctrl && !shift && !alt && key == "y" {
            return Some(Action::Redo);
        }
        Action::ALL.into_iter().find(|a| a.keys().is_some_and(|b| b.key == key && b.ctrl == ctrl && b.shift == shift && b.alt == alt))
    }

    /// Shortcut text for menus, e.g. "Ctrl+Shift+G".
    pub fn shortcut_label(self) -> Option<String> {
        let b = self.keys()?;
        let mut s = String::new();
        if b.ctrl {
            s.push_str("Ctrl+");
        }
        if b.alt {
            s.push_str("Alt+");
        }
        if b.shift {
            s.push_str("Shift+");
        }
        s.push_str(&match b.key {
            "delete" => "Del".to_string(),
            k => k.to_uppercase(),
        });
        Some(s)
    }
}

impl Editor {
    fn selection_ids(&self) -> Vec<String> {
        self.engine.borrow().selection().iter().map(|s| s.to_string()).collect()
    }

    /// Whether `a` makes sense now (menus hide the others; keys ignore them).
    pub(crate) fn action_available(&self, a: Action) -> bool {
        let e = self.engine.borrow();
        let doc = e.document();
        let sel = e.selection();
        let kinds = || sel.iter().filter_map(|id| doc.get(*id)).map(|n| n.kind);
        let same_parent = || sel.iter().filter_map(|id| doc.get(*id)).map(|n| n.parent).collect::<std::collections::HashSet<_>>().len() == 1;
        match a {
            Action::Copy | Action::Cut | Action::Duplicate | Action::Delete | Action::CopyAsPng | Action::Group | Action::FrameSelection | Action::AddAutoLayout
            | Action::Flatten | Action::ToggleVisible | Action::ToggleLocked | Action::BringToFront | Action::BringForward | Action::SendBackward
            | Action::SendToBack | Action::ZoomToSelection => !sel.is_empty(),
            Action::Ungroup => kinds().any(|k| matches!(k, NodeKind::Group | NodeKind::Frame | NodeKind::BooleanOperation)),
            Action::CreateComponent => !sel.is_empty() && kinds().all(|k| k != NodeKind::Component && k != NodeKind::ComponentSet),
            Action::DetachInstance => kinds().any(|k| k == NodeKind::Instance),
            Action::UseAsMask => sel.len() >= 2 && same_parent(),
            Action::Rename => sel.len() == 1,
            Action::AlignLeft | Action::AlignHCenter | Action::AlignRight | Action::AlignTop | Action::AlignVCenter | Action::AlignBottom => {
                sel.len() >= 2 || sel.first().and_then(|id| doc.get(*id)).and_then(|n| n.parent).and_then(|p| doc.get(p)).is_some_and(|p| p.kind != NodeKind::Page)
            }
            Action::DistributeH | Action::DistributeV => sel.len() >= 3,
            Action::DeletePage(_) => doc.pages().len() > 1,
            Action::OpenRecent(i) => i < self.recent.len(),
            _ => true,
        }
    }

    /// Menu text, which may depend on the selection (Hide vs Show…).
    pub(crate) fn action_label(&self, a: Action) -> String {
        let e = self.engine.borrow();
        let first = e.selection().first().and_then(|id| e.document().get(*id));
        match a {
            Action::ToggleVisible => if first.is_some_and(|n| !n.props.visible) { "Show" } else { "Hide" }.into(),
            Action::ToggleLocked => if first.is_some_and(|n| n.props.locked) { "Unlock" } else { "Lock" }.into(),
            Action::OpenRecent(i) => self.recent.get(i).and_then(|p| p.file_name()).map_or("Open recent".into(), |n| n.to_string_lossy().to_string()),
            other => other.label().into(),
        }
    }

    pub(crate) fn perform(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_available(a) {
            return;
        }
        let sel = self.selection_ids();
        let reorder = |this: &mut Editor, order: &str, cx: &mut Context<Editor>| {
            this.run(json!({"command": "reorder_nodes", "ids": this.selection_ids(), "order": order}), cx);
        };
        let align = |this: &mut Editor, align: &str, cx: &mut Context<Editor>| {
            this.run(json!({"command": "align_nodes", "ids": this.selection_ids(), "align": align}), cx);
        };
        let distribute = |this: &mut Editor, axis: &str, cx: &mut Context<Editor>| {
            this.run(json!({"command": "distribute_nodes", "ids": this.selection_ids(), "axis": axis}), cx);
        };
        match a {
            Action::Undo => {
                self.run(json!({"command": "undo"}), cx);
            }
            Action::Redo => {
                self.run(json!({"command": "redo"}), cx);
            }
            Action::Copy => self.copy(cx),
            Action::Cut => {
                self.copy(cx);
                self.run(json!({"command": "delete_nodes", "ids": sel}), cx);
            }
            Action::Paste => self.paste(cx),
            Action::CopyAsPng => self.copy_as_png(cx),
            Action::Duplicate => self.duplicate(cx),
            Action::Delete => {
                self.run(json!({"command": "delete_nodes", "ids": sel}), cx);
            }
            Action::SelectAll => {
                let mut e = self.engine.borrow_mut();
                let all = crate::nav::select_all_scope(e.document(), e.current_page(), e.selection());
                e.select(all);
            }
            Action::Group => {
                self.run_and_select(json!({"command": "group_nodes", "ids": sel}), cx);
            }
            Action::Ungroup => {
                self.run(json!({"command": "ungroup_nodes", "ids": sel}), cx);
            }
            Action::FrameSelection => {
                self.run_and_select(json!({"command": "group_nodes", "ids": sel, "type": "FRAME", "name": "Frame"}), cx);
            }
            Action::AddAutoLayout => self.add_auto_layout(cx),
            Action::CreateComponent => {
                self.run_and_select(json!({"command": "create_component", "ids": sel}), cx);
            }
            Action::DetachInstance => {
                self.run(json!({"command": "detach_instance", "ids": sel}), cx);
            }
            Action::Flatten => {
                self.run(json!({"command": "flatten_nodes", "ids": sel}), cx);
            }
            Action::UseAsMask => self.use_as_mask(sel, cx),
            Action::BringToFront => reorder(self, "BRING_TO_FRONT", cx),
            Action::BringForward => reorder(self, "BRING_FORWARD", cx),
            Action::SendBackward => reorder(self, "SEND_BACKWARD", cx),
            Action::SendToBack => reorder(self, "SEND_TO_BACK", cx),
            Action::ToggleVisible | Action::ToggleLocked => {
                let (key, value) = {
                    let e = self.engine.borrow();
                    let first = e.selection().first().and_then(|id| e.document().get(*id));
                    match a {
                        Action::ToggleVisible => ("visible", !first.is_some_and(|n| n.props.visible)),
                        _ => ("locked", !first.is_some_and(|n| n.props.locked)),
                    }
                };
                let updates: Vec<_> = sel.iter().map(|id| json!({"id": id, key: value})).collect();
                self.run(json!({"command": "update_nodes", "updates": updates}), cx);
            }
            Action::Rename => {
                let id = self.engine.borrow().selection().first().copied();
                if let Some(id) = id {
                    self.start_rename(id, window, cx);
                }
            }
            Action::AlignLeft => align(self, "LEFT", cx),
            Action::AlignHCenter => align(self, "HORIZONTAL_CENTER", cx),
            Action::AlignRight => align(self, "RIGHT", cx),
            Action::AlignTop => align(self, "TOP", cx),
            Action::AlignVCenter => align(self, "VERTICAL_CENTER", cx),
            Action::AlignBottom => align(self, "BOTTOM", cx),
            Action::DistributeH => distribute(self, "HORIZONTAL", cx),
            Action::DistributeV => distribute(self, "VERTICAL", cx),
            Action::ZoomToFit => self.fit_page(),
            Action::ZoomToSelection => self.fit(),
            Action::ToggleRulers => self.show_rulers = !self.show_rulers,
            Action::ToggleLayoutGrids => {
                self.show_grids = !self.show_grids;
                self.set_status(if self.show_grids { "Layout grids shown".into() } else { "Layout grids hidden".into() });
            }
            Action::Zoom100 => {
                let mut c = self.camera.get();
                let b = self.canvas_bounds.get();
                c.zoom_at(f32::from(b.size.width) as f64 / 2.0, f32::from(b.size.height) as f64 / 2.0, 1.0 / c.zoom);
                self.camera.set(c);
            }
            Action::ZoomIn => self.zoom_center(2f64.sqrt()),
            Action::ZoomOut => self.zoom_center(1.0 / 2f64.sqrt()),
            Action::New => cx.emit(crate::editor::EditorEvent::NewFile),
            Action::Open => cx.emit(crate::editor::EditorEvent::OpenDialog),
            Action::CloseTab => self.close_tab(window, cx),
            Action::NextTab => cx.emit(crate::editor::EditorEvent::SwitchTab(1)),
            Action::PrevTab => cx.emit(crate::editor::EditorEvent::SwitchTab(-1)),
            Action::GoHome => cx.emit(crate::editor::EditorEvent::GoHome),
            Action::NewWindow => cx.emit(crate::editor::EditorEvent::NewWindow),
            Action::Save => self.save(cx),
            Action::SaveAs => self.save_as(cx),
            Action::Export => self.export_selection(cx),
            Action::PlaceImage => self.place_image_dialog(cx),
            Action::RenamePage(id) => self.start_rename(id, window, cx),
            Action::DuplicatePage(id) => {
                if self.run(json!({"command": "duplicate_nodes", "ids": [id.to_string()]}), cx).is_some() {
                    self.needs_fit = true;
                }
            }
            Action::OpenRecent(i) => {
                if let Some(path) = self.recent.get(i).cloned() {
                    cx.emit(crate::editor::EditorEvent::Open { path, new_tab: false });
                }
            }
            Action::DeletePage(id) => {
                if self.run(json!({"command": "delete_nodes", "ids": [id.to_string()]}), cx).is_some() {
                    self.needs_fit = true;
                }
            }
        }
        cx.notify();
    }

    /// Runs a command that returns {"id"} and selects that layer.
    fn run_and_select(&mut self, cmd: serde_json::Value, cx: &mut Context<Self>) {
        if let Some(r) = self.run(cmd, cx)
            && let Some(id) = r["id"].as_str().and_then(|s| s.parse().ok())
        {
            self.engine.borrow_mut().select(vec![id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_are_unique_and_round_trip() {
        let mut seen = std::collections::HashSet::new();
        for a in Action::ALL {
            if let Some(b) = a.keys() {
                assert!(seen.insert((b.ctrl, b.shift, b.alt, b.key)), "{a:?} reuses a binding");
                assert_eq!(Action::from_keys(b.key, b.ctrl, b.shift, b.alt), Some(a));
            }
        }
        assert_eq!(Action::from_keys("backspace", false, false, false), Some(Action::Delete));
        assert_eq!(Action::from_keys("y", true, false, false), Some(Action::Redo));
        assert_eq!(Action::Ungroup.shortcut_label().as_deref(), Some("Ctrl+Shift+G"));
        assert_eq!(Action::from_keys("v", false, false, false), None, "tools are not actions");
    }
}
