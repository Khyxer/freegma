//! Freegma desktop app.
//!
//!   freegma [design.fgm]
//!
//! Canvas: wheel pans · Ctrl+wheel zooms · middle-drag or Space+drag pans ·
//! click selects (Ctrl+click / double-click: deep select) · drag moves · arrows nudge.
//! Tools: V move · F frame · R rectangle · O ellipse · T text · H hand.
//! Edit: Ctrl+C/X/V · Ctrl+D duplicate · Ctrl+G group · Ctrl+Shift+G ungroup · Ctrl+Alt+G frame
//! selection · Ctrl while dragging disables snapping.
//! Keys: Ctrl+Z / Ctrl+Shift+Z undo/redo · Delete · Enter edit/enter group · Esc parent ·
//! Ctrl+S save · Shift+1 fit · Shift+0 100% · Ctrl+/- zoom.

mod assets;
mod canvas;
mod editor;
mod image_import;
mod live;
mod panels;
mod pen;
mod snap;
mod style_panel;
mod text_edit;
mod text_field;
mod text_util;
mod theme;
mod tools;
mod vector_edit;

use editor::Editor;
use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let path = std::env::args().nth(1).map(std::path::PathBuf::from);
    application().run(move |cx: &mut App| {
        text_field::bind_keys(cx);
        text_edit::bind_keys(cx);
        let fonts = theme::UI_FONTS.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("couldn't load UI fonts: {e}");
        }
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |window, cx| {
                let view = cx.new(|cx| Editor::new(path, cx));
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
                view
            },
        )
        .expect("open window");
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
