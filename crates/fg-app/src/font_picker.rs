//! Text section helpers: font family picker (searchable list of bundled and
//! system fonts) and the style dropdown (weight + italic, like Figma).

use crate::editor::Editor;
use crate::theme::*;
use crate::text_edit::TextToggle;
use fg_model::text_style::{self, TextDecoration, TextStyle};
use fg_render::text::{FontFamily, list_fonts};
use gpui::{Context, SharedString, Window, anchored, deferred, div, prelude::*, px, rgb, uniform_list};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MENU_KEY: &str = "font_family";
pub(crate) const SEARCH_KEY: &str = "font_search";

/// Figma's style names for each weight.
pub(crate) fn weight_name(w: u16) -> &'static str {
    match w {
        ..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semi Bold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    }
}

pub(crate) fn style_name(weight: u16, italic: bool) -> String {
    match (weight_name(weight), italic) {
        ("Regular", true) => "Italic".into(),
        (n, true) => format!("{n} Italic"),
        (n, false) => n.into(),
    }
}

pub(crate) fn find_family(name: &str) -> Option<&'static FontFamily> {
    list_fonts().iter().find(|f| f.family.eq_ignore_ascii_case(name))
}

/// Families matching the picker's search text.
fn matches(query: &str) -> Vec<&'static FontFamily> {
    let q = query.trim().to_lowercase();
    list_fonts().iter().filter(|f| f.family.to_lowercase().contains(&q)).collect()
}

/// Nearest available weight of `family` to `weight`.
fn nearest_weight(family: &FontFamily, weight: u16) -> u16 {
    family.weights.iter().copied().min_by_key(|w| (*w as i32 - weight as i32).abs()).unwrap_or(weight)
}

fn trigger(label: String, warn: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(4.))
        .h(px(24.))
        .px(px(6.))
        .rounded(px(3.))
        .bg(rgb(BG_FIELD))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(if warn { WARNING } else { TEXT })).child(label))
        .child(div().text_color(rgb(TEXT_MUTED)).child("▾"))
}

impl Editor {
    /// Font family button; opens a searchable list of fonts.
    pub(crate) fn font_family_picker(&mut self, family: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.open_menu.as_deref() == Some(MENU_KEY);
        let missing = family.as_deref().is_some_and(|f| find_family(f).is_none());
        let label = match &family {
            Some(f) if missing => format!("{f} (missing)"),
            Some(f) => f.clone(),
            None => "Mixed".into(),
        };
        let button = div().id("font-family").flex_1().min_w_0().child(trigger(label, missing)).on_click(cx.listener(|this, _, window, cx| {
            let just_closed = this.menu_closed.as_ref().is_some_and(|(m, at)| m == MENU_KEY && at.elapsed() < Duration::from_millis(400));
            this.menu_closed = None;
            if this.open_menu.as_deref() == Some(MENU_KEY) || just_closed {
                this.open_menu = None;
            } else {
                this.open_menu = Some(MENU_KEY.into());
                this.font_query.clear();
                if let Some(f) = this.fields.get(SEARCH_KEY).cloned() {
                    f.update(cx, |f, cx| {
                        f.set_text("", window);
                        f.focus_select_all(window, cx);
                    });
                } else {
                    this.focus_font_search = true;
                }
            }
            cx.notify();
        }));
        let mut wrap = div().flex().flex_col().flex_1().min_w_0().child(button);
        if open {
            let search = self.field(SEARCH_KEY, self.font_query.clone(), window, cx);
            if std::mem::take(&mut self.focus_font_search) {
                search.update(cx, |f, cx| f.focus_select_all(window, cx));
            }
            search.update(cx, |f, _| f.set_placeholder("Search fonts"));
            let found = matches(&self.font_query);
            let count = found.len();
            let current = family.clone();
            let list = uniform_list("font-list", count, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let found = matches(&this.font_query);
                range
                    .filter_map(|i| found.get(i).map(|f| (i, *f)))
                    .map(|(i, f)| {
                        let active = current.as_deref() == Some(f.family.as_str());
                        let name = f.family.clone();
                        div()
                            .id(SharedString::from(format!("font-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .px(px(8.))
                            .text_color(rgb(TEXT))
                            .hover(|s| s.bg(rgb(BG_SELECTED)))
                            .child(div().w(px(10.)).text_color(rgb(TEXT_MUTED)).child(if active { "✓" } else { "" }))
                            .child(div().overflow_hidden().child(f.family.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_menu = None;
                                this.pick_font_family(&name, cx);
                                cx.notify();
                            }))
                    })
                    .collect()
            }))
            .h(px((count.clamp(1, 12) * 24) as f32));
            let menu = div()
                .id("font-menu")
                .occlude()
                .flex()
                .flex_col()
                .w(px(220.))
                .p(px(4.))
                .gap(px(4.))
                .bg(rgb(BG_PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(4.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.open_menu = None;
                    this.menu_closed = Some((MENU_KEY.into(), Instant::now()));
                    cx.notify();
                }))
                .child(search)
                .child(if count == 0 { div().px(px(8.)).py(px(4.)).text_color(rgb(TEXT_MUTED)).child("No fonts found").into_any_element() } else { list.into_any_element() });
            wrap = wrap.child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(1));
        }
        wrap
    }

    /// Enter in the search box picks the first match.
    pub(crate) fn commit_font_search(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = matches(&self.font_query).first() {
            let name = f.family.clone();
            self.open_menu = None;
            self.pick_font_family(&name, cx);
        }
    }

    /// Sets the family of the selected text, keeping the style when the new
    /// family has it (otherwise the nearest weight).
    fn pick_font_family(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut style = json!({"font_family": name});
        if let (Some(fam), Some((weight, _))) = (find_family(name), self.text_style_value(cx)) {
            let w = nearest_weight(fam, weight);
            if w != weight {
                style["font_weight"] = w.into();
            }
        }
        self.apply_text_style(style, cx);
    }

    /// Current weight/italic of the selected text (None when mixed).
    fn text_style_value(&self, cx: &gpui::App) -> Option<(u16, bool)> {
        let st = self.shown_text_style(cx)?;
        Some((st.font_weight?, st.italic?))
    }

    /// Characters being edited on the canvas with a non-empty selection:
    /// text style changes go to them instead of the whole layer.
    pub(crate) fn text_range_target(&self, cx: &gpui::App) -> Option<(fg_model::NodeId, usize, usize)> {
        let (edit, _) = self.text_edit.as_ref()?;
        let e = edit.read(cx);
        let (start, end) = e.char_range();
        (start < end).then_some((e.node, start, end))
    }

    /// Text style shown in the panel: of the selected characters while
    /// editing, otherwise of the selected text layers (unset = mixed).
    pub(crate) fn shown_text_style(&self, cx: &gpui::App) -> Option<TextStyle> {
        let e = self.engine.borrow();
        let doc = e.document();
        if let Some((edit, _)) = &self.text_edit {
            let te = edit.read(cx);
            let n = doc.get(te.node)?;
            let (start, end) = te.char_range();
            let mut st = text_style::range_style(&n.props, start, end);
            if let Some(p) = &te.pending {
                st.merge(p);
            }
            return Some(st);
        }
        e.selection()
            .iter()
            .filter_map(|id| doc.get(*id))
            .filter(|n| n.kind == fg_model::NodeKind::Text)
            .map(|n| text_style::range_style(&n.props, 0, n.props.characters.chars().count()))
            .reduce(|a, b| a.common(&b))
    }

    /// Ctrl+B / Ctrl+I / Ctrl+U / Ctrl+Shift+X while editing text.
    pub(crate) fn toggle_text_style(&mut self, t: TextToggle, cx: &mut Context<Self>) {
        let st = self.shown_text_style(cx).unwrap_or_default();
        let style = match t {
            TextToggle::Bold => {
                let family = st.font_family.as_deref().and_then(find_family);
                let bold = st.font_weight.is_some_and(|w| w >= 600);
                let target = if bold { 400 } else { 700 };
                json!({"font_weight": family.map_or(target, |f| nearest_weight(f, target))})
            }
            TextToggle::Italic => json!({"italic": st.italic != Some(true)}),
            TextToggle::Underline => {
                json!({"text_decoration": if st.text_decoration == Some(TextDecoration::Underline) { "NONE" } else { "UNDERLINE" }})
            }
            TextToggle::Strikethrough => {
                json!({"text_decoration": if st.text_decoration == Some(TextDecoration::Strikethrough) { "NONE" } else { "STRIKETHROUGH" }})
            }
        };
        self.apply_text_style(style, cx);
        cx.notify();
    }

    /// Style dropdown (Regular, Bold Italic…) with the family's weights.
    pub(crate) fn font_style_dropdown(&mut self, family: Option<&str>, cx: &mut Context<Self>) -> gpui::Div {
        let current = self.text_style_value(cx);
        let fam = family.and_then(find_family);
        let mut styles: Vec<(u16, bool)> = match fam {
            Some(f) => f.weights.iter().flat_map(|w| [(*w, false), (*w, true)]).filter(|(_, i)| !i || f.italic).collect(),
            None => (1..=9).map(|w| (w * 100, false)).collect(),
        };
        if let Some(c) = current
            && !styles.contains(&c)
        {
            styles.push(c);
            styles.sort();
        }
        let label = current.map_or("Mixed".into(), |(w, i)| style_name(w, i));
        let options = styles.iter().map(|(w, i)| SharedString::from(style_name(*w, *i))).collect();
        let selected = current.and_then(|c| styles.iter().position(|s| *s == c));
        self.dropdown("font_style", trigger(label, false), options, selected, move |this, i, cx| {
            let (w, it) = styles[i];
            this.apply_text_style(json!({"font_weight": w, "italic": it}), cx);
        }, cx)
        .flex_1()
        .min_w_0()
    }

    /// Applies text style properties (a `TextStyle` as JSON) to the selected
    /// characters while editing text, otherwise to every selected text layer.
    pub(crate) fn apply_text_style(&mut self, style: Value, cx: &mut Context<Self>) {
        if let Some((edit, _)) = &self.text_edit
            && edit.read(cx).is_collapsed()
        {
            // Caret without a selection: the style waits for the next typed text.
            let Ok(style) = serde_json::from_value::<TextStyle>(style) else { return };
            edit.update(cx, |e, cx| {
                e.pending.get_or_insert_default().merge(&style);
                cx.notify();
            });
            cx.notify();
            return;
        }
        if let Some((id, start, end)) = self.text_range_target(cx) {
            self.run(json!({"command": "set_text_style", "ids": [id.to_string()], "start": start, "end": end, "style": style}), cx);
            return;
        }
        let ids: Vec<String> = {
            let e = self.engine.borrow();
            e.selection().iter().filter(|id| e.document().get(**id).is_some_and(|n| n.kind == fg_model::NodeKind::Text)).map(|id| id.to_string()).collect()
        };
        if !ids.is_empty() {
            self.run(json!({"command": "set_text_style", "ids": ids, "style": style}), cx);
        }
    }
}
