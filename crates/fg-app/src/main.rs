//! Freegma desktop app.
//!
//!   freegma [design.fgm]   (no file: the file browser)
//!
//! Canvas: wheel pans · Ctrl+wheel zooms · middle-drag or Space+drag pans ·
//! click selects (Ctrl+click / double-click: deep select) · drag moves · arrows nudge.
//! Tools: V move · F frame · R rectangle · O ellipse · T text · H hand.
//! Edit: Ctrl+C/X/V · Ctrl+D duplicate · Ctrl+G group · Ctrl+Shift+G ungroup · Ctrl+Alt+G frame
//! selection · Ctrl while dragging disables snapping.
//! Keys: Ctrl+Z / Ctrl+Shift+Z undo/redo · Delete · Enter edit/enter group · Esc parent ·
//! Shift+1 fit · Shift+0 100% · Ctrl+/- zoom.
//! Windows: Ctrl+Shift+N new window · drag tabs to reorder · right-click a tab to move it to a new window.
//! File: Ctrl+N new · Ctrl+O open · Ctrl+S save · Ctrl+Shift+S save as · Ctrl+Shift+E export PNG ·
//! Ctrl+Shift+C copy as PNG. Unsaved changes are copied to a recovery file every few seconds.

mod actions;
mod assets;
mod canvas;
mod context_menu;
mod editor;
mod file_ops;
mod home;
mod font_picker;
mod image_import;
mod inspect;
mod layers;
mod layout_ui;
mod rulers;
mod live;
mod panels;
mod nav;
mod paint_edit;
mod paint_edit_ui;
mod pen;
mod recent;
mod snap;
mod style_panel;
mod styles_ui;
mod text_edit;
mod text_field;
mod text_util;
mod theme;
mod tools;
mod vector_edit;
mod widgets;
mod workspace;

use workspace::Windows;
use gpui::App;
use gpui_platform::application;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let path = std::env::args().nth(1).map(std::path::PathBuf::from);
    // Scan the installed fonts in the background (the font picker and the
    // missing-font check need the list).
    std::thread::spawn(|| fg_render::text::list_fonts());
    application().run(move |cx: &mut App| {
        text_field::bind_keys(cx);
        text_edit::bind_keys(cx);
        let fonts = theme::UI_FONTS.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("couldn't load UI fonts: {e}");
        }
        Windows::init(cx);
        workspace::open_window(workspace::WindowInit::Home(path.clone()), cx);
        // The app lives while it has windows (Ctrl+Shift+N opens more).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
