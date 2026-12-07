//! Right-click menus (canvas, layers, pages). Entries are editor actions,
//! so labels, shortcuts and behavior come from `actions.rs`.

use crate::actions::Action;
use crate::editor::Editor;
use crate::theme::*;
use fg_model::NodeId;
use gpui::{AnyElement, Context, Pixels, Point, SharedString, anchored, deferred, div, prelude::*, px, rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuEntry {
    Action(Action),
    Separator,
}

pub(crate) struct ContextMenu {
    /// Window position of the click.
    pub at: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
}

use MenuEntry::{Action as A, Separator as Sep};

/// Menu for selected layers (Figma's order).
pub(crate) fn selection_menu() -> Vec<MenuEntry> {
    vec![
        A(Action::Copy),
        A(Action::Cut),
        A(Action::Paste),
        A(Action::CopyAsPng),
        Sep,
        A(Action::Duplicate),
        A(Action::Delete),
        A(Action::Rename),
        Sep,
        A(Action::BringToFront),
        A(Action::BringForward),
        A(Action::SendBackward),
        A(Action::SendToBack),
        Sep,
        A(Action::Group),
        A(Action::FrameSelection),
        A(Action::Ungroup),
        A(Action::AddAutoLayout),
        Sep,
        A(Action::Flatten),
        A(Action::UseAsMask),
        Sep,
        A(Action::CreateComponent),
        A(Action::DetachInstance),
        Sep,
        A(Action::ToggleVisible),
        A(Action::ToggleLocked),
        Sep,
        A(Action::ZoomToSelection),
        A(Action::Export),
    ]
}

/// Menu for empty canvas.
pub(crate) fn canvas_menu() -> Vec<MenuEntry> {
    vec![A(Action::Paste), A(Action::PlaceImage), Sep, A(Action::SelectAll), Sep, A(Action::ZoomToFit), A(Action::Zoom100)]
}

pub(crate) fn page_menu(page: NodeId) -> Vec<MenuEntry> {
    vec![A(Action::RenamePage(page)), A(Action::DuplicatePage(page)), Sep, A(Action::DeletePage(page))]
}

/// The File menu: new/open, recent files, save and export.
pub(crate) fn file_menu(recent: usize) -> Vec<MenuEntry> {
    let mut v = vec![A(Action::GoHome), Sep, A(Action::New), A(Action::Open), Sep];
    v.extend((0..recent).map(|i| A(Action::OpenRecent(i))));
    v.extend([Sep, A(Action::Save), A(Action::SaveAs), Sep, A(Action::PlaceImage), A(Action::Export)]);
    v
}

/// Drops unavailable actions, and separators that would end up doubled or at the ends.
fn tidy(entries: Vec<MenuEntry>, available: impl Fn(Action) -> bool) -> Vec<MenuEntry> {
    let mut out: Vec<MenuEntry> = vec![];
    for e in entries {
        match e {
            A(a) if available(a) => out.push(e),
            Sep if out.last().is_some_and(|l| *l != Sep) => out.push(e),
            _ => {}
        }
    }
    while out.last() == Some(&Sep) {
        out.pop();
    }
    out
}

impl Editor {
    pub(crate) fn open_context_menu(&mut self, at: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        let entries = tidy(entries, |a| self.action_available(a));
        self.context_menu = (!entries.is_empty()).then_some(ContextMenu { at, entries });
        cx.notify();
    }

    /// Right column of a menu row: the shortcut, or the folder of a recent file.
    fn action_hint(&self, a: Action) -> String {
        match a {
            Action::OpenRecent(i) => self.recent.get(i).and_then(|p| p.parent()).and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            a => a.shortcut_label().unwrap_or_default(),
        }
    }

    pub(crate) fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let mut list = div()
            .id("context-menu")
            .occlude()
            .flex()
            .flex_col()
            .py(px(4.))
            .min_w(px(220.))
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(11.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }));
        for (i, entry) in menu.entries.iter().enumerate() {
            list = match *entry {
                Sep => list.child(div().my(px(4.)).h(px(1.)).bg(rgb(BORDER))),
                A(action) => list.child(
                    div()
                        .id(SharedString::from(format!("cm-{i}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(24.))
                        .h(px(24.))
                        .px(px(12.))
                        .text_color(rgb(TEXT))
                        .hover(|s| s.bg(rgb(ACCENT)))
                        .child(self.action_label(action))
                                                .child(div().text_color(rgb(TEXT_MUTED)).child(self.action_hint(action)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.perform(action, window, cx);
                        })),
                ),
            };
        }
        Some(deferred(anchored().position(menu.at).snap_to_window_with_margin(px(8.)).child(list)).with_priority(2).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_drops_unavailable_and_extra_separators() {
        let entries = vec![Sep, A(Action::Copy), Sep, Sep, A(Action::Ungroup), Sep, A(Action::Paste), Sep];
        let out = tidy(entries, |a| a != Action::Ungroup);
        assert_eq!(out, vec![A(Action::Copy), Sep, A(Action::Paste)]);
    }
}
