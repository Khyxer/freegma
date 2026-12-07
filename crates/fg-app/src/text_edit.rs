//! In-canvas text editing. Edits go straight into the document (one merged
//! undo step per editing session), so what you type is rendered by the real
//! text pipeline. Caret, selection and hit-testing use the Parley layout.

use fg_api::{Command, Engine};
use fg_model::{NodeId, Props};
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, EventEmitter, FocusHandle, KeyBinding, PathBuilder,
    Pixels, Point, UTF16Selection, Window, actions, point, px, rgb, rgba,
};
use kurbo::Affine;
use parley::{Affinity, Cursor, Selection};
use serde_json::json;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

use crate::text_util::{range_from_utf16, range_to_utf16};
use fg_render::text::LineShifts;

actions!(
    canvas_text,
    [
        Backspace, Delete, Left, Right, Up, Down, SelectLeft, SelectRight, SelectUp, SelectDown, WordLeft, WordRight,
        Home, End, SelectAll, Copy, Cut, Paste, Newline, Exit, ToggleBold, ToggleItalic, ToggleUnderline,
        ToggleStrikethrough
    ]
);

pub const CONTEXT: &str = "CanvasText";

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("ctrl-c", Copy, c),
        KeyBinding::new("ctrl-x", Cut, c),
        KeyBinding::new("ctrl-v", Paste, c),
        KeyBinding::new("enter", Newline, c),
        KeyBinding::new("escape", Exit, c),
        KeyBinding::new("ctrl-b", ToggleBold, c),
        KeyBinding::new("ctrl-i", ToggleItalic, c),
        KeyBinding::new("ctrl-u", ToggleUnderline, c),
        KeyBinding::new("ctrl-shift-x", ToggleStrikethrough, c),
    ]);
}

pub enum TextEditEvent {
    Changed,
    Exit,
    /// Bold / italic / underline / strikethrough shortcut on the selected text.
    Toggle(TextToggle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextToggle {
    Bold,
    Italic,
    Underline,
    Strikethrough,
}

pub struct TextEdit {
    pub focus: FocusHandle,
    engine: Rc<RefCell<Engine>>,
    pub node: NodeId,
    selection: Selection,
    marked: Option<Range<usize>>,
    pub merge_key: String,
    /// Text-local coordinates → window coordinates (logical px).
    pub to_window: Affine,
    pub zoom: f64,
    dragging: bool,
    /// Style for the next typed text, set by a style change with a collapsed
    /// caret (Ctrl+B with nothing selected, like Figma). Cleared when the caret moves.
    pub pending: Option<fg_model::TextStyle>,
}

impl EventEmitter<TextEditEvent> for TextEdit {}

impl TextEdit {
    pub fn new(engine: Rc<RefCell<Engine>>, node: NodeId, merge_key: String, select_all: bool, cx: &mut Context<Self>) -> Self {
        let mut me = Self {
            focus: cx.focus_handle(),
            engine,
            node,
            selection: Selection::default(),
            marked: None,
            merge_key,
            to_window: Affine::IDENTITY,
            zoom: 1.0,
            dragging: false,
            pending: None,
        };
        let len = me.content().len();
        let layout = me.layout();
        me.selection = if select_all {
            Selection::new(Cursor::from_byte_index(&layout, 0, Affinity::Downstream), Cursor::from_byte_index(&layout, len, Affinity::Upstream))
        } else {
            Selection::from_byte_index(&layout, len, Affinity::Upstream)
        };
        me
    }

    fn props(&self) -> Option<Props> {
        self.engine.borrow().document().get(self.node).map(|n| n.props.clone())
    }

    pub fn content(&self) -> String {
        self.props().map(|p| p.characters).unwrap_or_default()
    }

    fn layout(&self) -> fg_render::text::TextLayout {
        fg_render::text::layout(&self.props().unwrap_or_default())
    }

    /// Layout plus the paragraph-spacing shifts that convert its y to the drawn y.
    fn layout_shifts(&self) -> (fg_render::text::TextLayout, LineShifts) {
        let p = self.props().unwrap_or_default();
        let l = fg_render::text::layout(&p);
        let s = LineShifts::of(&p, &l);
        (l, s)
    }

    fn range(&self) -> Range<usize> {
        self.selection.text_range()
    }

    /// Replaces `range` with `text` in the document and puts the caret after it.
    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let content = self.content();
        let range = range.start.min(content.len())..range.end.min(content.len());
        let new = format!("{}{}{}", &content[..range.start], text, &content[range.end..]);
        let id = self.node.to_string();
        let mut commands = vec![json!({"command": "update_nodes", "updates": [{"id": id, "characters": new}]})];
        if let Some(style) = self.pending.take().filter(|_| !text.is_empty()) {
            // The typed text takes the pending style, in the same undo step.
            let start = fg_model::text_style::byte_to_char(&content, range.start);
            let end = start + text.chars().count();
            commands.push(json!({"command": "set_text_style", "ids": [id], "start": start, "end": end, "style": style}));
        }
        let cmd: Command = serde_json::from_value(json!({"command": "batch", "label": "Edit text", "commands": commands})).expect("valid command");
        let _ = self.engine.borrow_mut().execute_merged(cmd, "user", Some(&self.merge_key));
        let caret = range.start + text.len();
        self.selection = Selection::from_byte_index(&self.layout(), caret, Affinity::Upstream);
        cx.emit(TextEditEvent::Changed);
        cx.notify();
    }

    fn set_selection(&mut self, s: Selection, cx: &mut Context<Self>) {
        if s != self.selection {
            self.pending = None;
        }
        self.selection = s;
        cx.emit(TextEditEvent::Changed);
        cx.notify();
    }

    fn prev_boundary(content: &str, offset: usize) -> usize {
        content.grapheme_indices(true).rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    fn next_boundary(content: &str, offset: usize) -> usize {
        content.grapheme_indices(true).find_map(|(i, _)| (i > offset).then_some(i)).unwrap_or(content.len())
    }

    // ---- Actions -----------------------------------------------------------

    pub fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let mut r = self.range();
        if r.is_empty() {
            r.start = Self::prev_boundary(&self.content(), r.start);
        }
        self.replace(r, "", cx);
    }

    pub fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let mut r = self.range();
        if r.is_empty() {
            r.end = Self::next_boundary(&self.content(), r.end);
        }
        self.replace(r, "", cx);
    }

    pub fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.layout();
        let s = if self.selection.is_collapsed() { self.selection.previous_visual(&l, false) } else { Selection::from_byte_index(&l, self.range().start, Affinity::Downstream) };
        self.set_selection(s, cx);
    }

    pub fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.layout();
        let s = if self.selection.is_collapsed() { self.selection.next_visual(&l, false) } else { Selection::from_byte_index(&l, self.range().end, Affinity::Upstream) };
        self.set_selection(s, cx);
    }

    pub fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.previous_line(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.next_line(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.previous_visual(&self.layout(), true);
        self.set_selection(s, cx);
    }

    pub fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.next_visual(&self.layout(), true);
        self.set_selection(s, cx);
    }

    pub fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.previous_line(&self.layout(), true);
        self.set_selection(s, cx);
    }

    pub fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.next_line(&self.layout(), true);
        self.set_selection(s, cx);
    }

    pub fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.previous_visual_word(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.next_visual_word(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.line_start(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection.line_end(&self.layout(), false);
        self.set_selection(s, cx);
    }

    pub fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.layout();
        let len = self.content().len();
        self.set_selection(Selection::new(Cursor::from_byte_index(&l, 0, Affinity::Downstream), Cursor::from_byte_index(&l, len, Affinity::Upstream)), cx);
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.range();
        if !r.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content()[r].to_string()));
        }
    }

    pub fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.range();
        if !r.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content()[r.clone()].to_string()));
            self.replace(r, "", cx);
        }
    }

    pub fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let r = self.range();
            self.replace(r, &text, cx);
        }
    }

    pub fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.range();
        self.replace(r, "\n", cx);
    }

    pub fn exit(&mut self, _: &Exit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextEditEvent::Exit);
    }

    pub fn toggle_bold(&mut self, _: &ToggleBold, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextEditEvent::Toggle(TextToggle::Bold));
    }

    pub fn toggle_italic(&mut self, _: &ToggleItalic, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextEditEvent::Toggle(TextToggle::Italic));
    }

    pub fn toggle_underline(&mut self, _: &ToggleUnderline, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextEditEvent::Toggle(TextToggle::Underline));
    }

    pub fn toggle_strikethrough(&mut self, _: &ToggleStrikethrough, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextEditEvent::Toggle(TextToggle::Strikethrough));
    }

    /// Selected characters (character indices, end exclusive).
    pub fn is_collapsed(&self) -> bool {
        self.selection.is_collapsed()
    }

    pub fn char_range(&self) -> (usize, usize) {
        let content = self.content();
        let r = self.range();
        (fg_model::text_style::byte_to_char(&content, r.start), fg_model::text_style::byte_to_char(&content, r.end))
    }

    // ---- Mouse (positions in text-local coordinates) -------------------------

    pub fn mouse_down(&mut self, x: f64, y: f64, shift: bool, clicks: usize, cx: &mut Context<Self>) {
        let (l, shifts) = self.layout_shifts();
        let (x, y) = (x as f32, shifts.to_layout(y as f32));
        let s = match clicks {
            2 => Selection::word_from_point(&l, x, y),
            3.. => Selection::line_from_point(&l, x, y),
            _ if shift => self.selection.extend_to_point(&l, x, y),
            _ => Selection::from_point(&l, x, y),
        };
        self.dragging = clicks == 1;
        self.set_selection(s, cx);
    }

    pub fn mouse_drag(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.dragging {
            let (l, shifts) = self.layout_shifts();
            let s = self.selection.extend_to_point(&l, x as f32, shifts.to_layout(y as f32));
            self.set_selection(s, cx);
        }
    }

    pub fn mouse_up(&mut self) {
        self.dragging = false;
    }

    // ---- Painting ------------------------------------------------------------

    fn local_rect_to_window(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> [Point<Pixels>; 4] {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| {
            let p = self.to_window * kurbo::Point::new(x, y);
            point(px(p.x as f32), px(p.y as f32))
        })
    }

    fn fill_quad(window: &mut Window, pts: [Point<Pixels>; 4], color: gpui::Rgba) {
        let mut pb = PathBuilder::fill();
        pb.move_to(pts[0]);
        pb.line_to(pts[1]);
        pb.line_to(pts[2]);
        pb.line_to(pts[3]);
        pb.close();
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    }

    /// Paints the selection highlight and caret over the canvas.
    pub fn paint(&self, window: &mut Window) {
        let (l, shifts) = self.layout_shifts();
        if self.selection.is_collapsed() {
            let w = 1.5 / self.zoom.max(0.01);
            let bb = self.selection.focus().geometry(&l, w as f32);
            let dy = shifts.at(((bb.y0 + bb.y1) / 2.0) as f32) as f64;
            let (x0, y0, x1, mut y1) = (bb.x0, bb.y0 + dy, bb.x1, bb.y1 + dy);
            if y1 - y0 < 1.0 {
                // Empty text: caret as tall as one line.
                let p = self.props().unwrap_or_default();
                y1 = y0 + p.line_height.unwrap_or(p.font_size * 1.2);
            }
            Self::fill_quad(window, self.local_rect_to_window(x0, y0, x1, y1), rgb(crate::theme::ACCENT));
        } else {
            for (bb, line) in self.selection.geometry(&l) {
                let dy = shifts.line(line) as f64;
                Self::fill_quad(window, self.local_rect_to_window(bb.x0, bb.y0 + dy, bb.x1, bb.y1 + dy), rgba(0x0d99ff55));
            }
        }
    }

    fn window_bounds_for(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        let (l, shifts) = self.layout_shifts();
        let s = Selection::new(Cursor::from_byte_index(&l, range.start, Affinity::Downstream), Cursor::from_byte_index(&l, range.end, Affinity::Upstream));
        let bb = if range.is_empty() { s.focus().geometry(&l, 1.0) } else { s.geometry(&l).first()?.0 };
        let dy = shifts.at(((bb.y0 + bb.y1) / 2.0) as f32) as f64;
        let pts = self.local_rect_to_window(bb.x0, bb.y0 + dy, bb.x1, bb.y1 + dy);
        Some(Bounds::from_corners(pts[0], pts[2]))
    }
}

impl EntityInputHandler for TextEdit {
    fn text_for_range(&mut self, r16: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let content = self.content();
        let r = range_from_utf16(&content, &r16);
        actual.replace(range_to_utf16(&content, &r));
        content.get(r).map(str::to_string)
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let content = self.content();
        let reversed = self.selection.anchor().index() > self.selection.focus().index();
        Some(UTF16Selection { range: range_to_utf16(&content, &self.range()), reversed })
    }

    fn set_selected_text_range(&mut self, r16: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let r = range_from_utf16(&self.content(), &r16);
        let l = self.layout();
        self.set_selection(Selection::new(Cursor::from_byte_index(&l, r.start, Affinity::Downstream), Cursor::from_byte_index(&l, r.end, Affinity::Upstream)), cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content().encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let content = self.content();
        self.marked.as_ref().map(|r| range_to_utf16(&content, r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, r16: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let content = self.content();
        let r = r16.map(|r| range_from_utf16(&content, &r)).or(self.marked.take()).unwrap_or(self.range());
        self.marked = None;
        self.replace(r, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        r16: Option<Range<usize>>,
        text: &str,
        _new_sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.content();
        let r = r16.map(|r| range_from_utf16(&content, &r)).or(self.marked.clone()).unwrap_or(self.range());
        let start = r.start;
        self.replace(r, text, cx);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
    }

    fn bounds_for_range(&mut self, r16: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let r = range_from_utf16(&self.content(), &r16);
        self.window_bounds_for(r)
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let local = self.to_window.inverse() * kurbo::Point::new(f32::from(p.x) as f64, f32::from(p.y) as f64);
        let (l, shifts) = self.layout_shifts();
        let c = Cursor::from_point(&l, local.x as f32, shifts.to_layout(local.y as f32));
        Some(crate::text_util::offset_to_utf16(&self.content(), c.index()))
    }
}
