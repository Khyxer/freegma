//! Small building blocks shared by the side panels: sections, headers,
//! labeled fields and buttons.

use crate::text_field::TextField;
use crate::theme::*;
use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px, rgb, svg};

/// Title of a left-panel group (Pages, Layers).
pub(crate) fn section_title(title: &'static str) -> gpui::Div {
    div().px(px(16.)).pt(px(12.)).pb(px(6.)).text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)
}

/// A properties-panel section: padded column with a bottom border.
pub(crate) fn section() -> gpui::Div {
    div().flex().flex_col().gap(px(6.)).px(px(16.)).py(px(12.)).border_b_1().border_color(rgb(BORDER))
}

/// Section header row: the title on the left, room for buttons on the right.
pub(crate) fn header(title: impl Into<SharedString>) -> gpui::Div {
    div().flex().items_center().justify_between().h(px(20.)).child(
        div().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.into()),
    )
}

/// Labeled input, Figma-style: a short muted prefix (fixed width, so fields
/// line up) inside the field row.
pub(crate) fn labeled(prefix: &'static str, field: Entity<TextField>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_1()
        .min_w_0()
        .child(div().w(px(14.)).flex_none().text_color(rgb(TEXT_MUTED)).child(prefix))
        .child(div().flex_1().min_w_0().child(field))
}

/// Like [`labeled`], with a prefix as wide as its text.
pub(crate) fn labeled_auto(prefix: &'static str, field: Entity<TextField>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_1()
        .min_w_0()
        .child(div().flex_none().text_color(rgb(TEXT_MUTED)).child(prefix))
        .child(div().flex_1().min_w_0().child(field))
}

pub(crate) fn row2(a: impl IntoElement, b: impl IntoElement) -> gpui::Div {
    div().flex().gap(px(8.)).child(a).child(b)
}

/// Small square button with a text glyph.
pub(crate) fn icon_button(id: impl Into<SharedString>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(3.))
        .text_color(rgb(TEXT_MUTED))
        .hover(|s| s.bg(rgb(BG_HOVER)).text_color(rgb(TEXT)))
        .child(label)
}

/// Small square button with one of our SVG icons (`tools.rs`).
pub(crate) fn svg_button(id: impl Into<SharedString>, icon: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(3.))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(svg().size(px(14.)).data(icon.as_bytes()).text_color(rgb(TEXT_MUTED)))
}

/// Segmented-control button.
pub(crate) fn toggle(id: impl Into<SharedString>, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.))
        .flex_1()
        .rounded(px(3.))
        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
        .bg(rgb(if active { BG_HOVER } else { BG_FIELD }))
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(label)
}

/// Plain text tooltip.
pub(crate) struct Tooltip(pub SharedString);

impl gpui::Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(4.)).rounded(px(4.)).bg(rgb(BG_PANEL)).border_1().border_color(rgb(BORDER)).text_color(rgb(TEXT)).text_size(px(11.)).child(self.0.clone())
    }
}

