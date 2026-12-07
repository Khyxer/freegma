//! "Code" section of the properties panel: read-only CSS (or Tailwind) for
//! the selected layer, with a copy button.

use crate::editor::Editor;
use crate::theme::*;
use crate::widgets::{header, icon_button, section};
use gpui::{ClipboardItem, Context, div, prelude::*, px, rgb};

impl Editor {
    pub(crate) fn code_section(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let id = {
            let e = self.engine.borrow();
            match e.selection() {
                [id] => *id,
                _ => return div(),
            }
        };
        let open = self.code_open;
        let toggle = icon_button("code-toggle", if open { "▾" } else { "▸" }).on_click(cx.listener(|this, _, _, cx| {
            this.code_open = !this.code_open;
            cx.notify();
        }));
        let mut buttons = div().flex().items_center().gap(px(2.));
        let (css, tailwind) = {
            let e = self.engine.borrow();
            if !open || e.document().get(id).is_none() {
                (String::new(), String::new())
            } else {
                (fg_api::css::css(e.document(), id), fg_api::css::tailwind(e.document(), id))
            }
        };
        let mut s = section();
        if open {
            let tw = self.code_tailwind;
            let text = if tw { tailwind } else { css };
            let copy_text = text.clone();
            let mode = icon_button("code-mode", if tw { "TW" } else { "CSS" }).w(px(32.)).on_click(cx.listener(|this, _, _, cx| {
                this.code_tailwind = !this.code_tailwind;
                cx.notify();
            }));
            let copy = icon_button("code-copy", "⧉").on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                this.set_status("Copied code".into());
            }));
            buttons = buttons.child(mode).child(copy);
            s = s.child(header("Code").child(div().flex().items_center().gap(px(2.)).child(buttons).child(toggle)));
            let mut body = div().flex().flex_col().gap(px(2.)).text_size(px(11.)).text_color(rgb(TEXT_MUTED));
            if tw {
                body = body.child(div().whitespace_normal().child(text));
            } else {
                for line in text.lines() {
                    body = body.child(div().child(line.to_string()));
                }
            }
            s.child(body)
        } else {
            s.child(header("Code").child(toggle))
        }
    }
}
