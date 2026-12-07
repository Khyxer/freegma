//! Canvas tools and the floating toolbar. Icons are original inline SVGs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Move,
    Frame,
    Rectangle,
    Ellipse,
    Text,
    Pen,
    Hand,
}

impl Tool {
    pub const ALL: [Tool; 7] = [Tool::Move, Tool::Frame, Tool::Rectangle, Tool::Ellipse, Tool::Pen, Tool::Text, Tool::Hand];

    pub fn from_key(key: &str) -> Option<Tool> {
        Some(match key {
            "v" => Tool::Move,
            "f" | "a" => Tool::Frame,
            "r" => Tool::Rectangle,
            "o" => Tool::Ellipse,
            "t" => Tool::Text,
            "p" => Tool::Pen,
            "h" => Tool::Hand,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "Move (V)",
            Tool::Frame => "Frame (F)",
            Tool::Rectangle => "Rectangle (R)",
            Tool::Ellipse => "Ellipse (O)",
            Tool::Text => "Text (T)",
            Tool::Pen => "Pen (P)",
            Tool::Hand => "Hand (H)",
        }
    }

    /// Node type created by shape tools.
    pub fn node_type(self) -> Option<&'static str> {
        match self {
            Tool::Frame => Some("FRAME"),
            Tool::Rectangle => Some("RECTANGLE"),
            Tool::Ellipse => Some("ELLIPSE"),
            _ => None,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Move => ICON_MOVE,
            Tool::Frame => ICON_FRAME,
            Tool::Rectangle => ICON_RECT,
            Tool::Ellipse => ICON_ELLIPSE,
            Tool::Text => ICON_TEXT,
            Tool::Pen => ICON_PEN,
            Tool::Hand => ICON_HAND,
        }
    }
}

const ICON_MOVE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 3.5 18.5 12l-6 1.2-3.1 6.3z" fill="black"/></svg>"#;
const ICON_FRAME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M8.5 3.5v17M15.5 3.5v17M3.5 8.5h17M3.5 15.5h17" stroke="black" stroke-width="1.6" fill="none"/></svg>"#;
const ICON_RECT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4.8" y="4.8" width="14.4" height="14.4" rx="1" stroke="black" stroke-width="1.6" fill="none"/></svg>"#;
const ICON_ELLIPSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="7.3" stroke="black" stroke-width="1.6" fill="none"/></svg>"#;
const ICON_TEXT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.5 7V5h13v2M12 5v14M9 19h6" stroke="black" stroke-width="1.6" fill="none"/></svg>"#;
const ICON_PEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 3.5 17.5 12 14 19.5h-4L6.5 12z" stroke="black" stroke-width="1.5" fill="none" stroke-linejoin="round"/><path d="M12 3.5v7.2" stroke="black" stroke-width="1.5"/><circle cx="12" cy="12" r="1.5" fill="black"/><path d="M9.5 19.5h5v1.5h-5z" fill="black"/></svg>"#;
const ICON_HAND: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M8.5 12.5V7a1.4 1.4 0 0 1 2.8 0v4.5M11.3 11V5.4a1.4 1.4 0 0 1 2.8 0V11M14.1 11V7a1.4 1.4 0 0 1 2.8 0v6.8a6 6 0 0 1-6 6h-.6a5.6 5.6 0 0 1-4.4-2.1l-2.4-3a1.4 1.4 0 0 1 2.1-1.9l1.9 1.8v-2.1" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

pub const ICON_EYE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M2.8 12s3.4-6 9.2-6 9.2 6 9.2 6-3.4 6-9.2 6-9.2-6-9.2-6z" stroke="black" stroke-width="1.5" fill="none" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.6" stroke="black" stroke-width="1.5" fill="none"/></svg>"#;
pub const ICON_EYE_OFF: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 14.5c1.9 1.9 4.6 3.5 8 3.5 5.8 0 9.2-6 9.2-6s-.9-1.6-2.6-3.2M14.6 6.5A9.6 9.6 0 0 0 12 6C6.2 6 2.8 12 2.8 12M4.5 19.5l15-15" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_LOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="6" y="10.5" width="12" height="9" rx="1.5" stroke="black" stroke-width="1.5" fill="none"/><path d="M8.7 10.5V8.2a3.3 3.3 0 0 1 6.6 0v2.3" stroke="black" stroke-width="1.5" fill="none"/></svg>"#;
pub const ICON_UNLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="6" y="10.5" width="12" height="9" rx="1.5" stroke="black" stroke-width="1.5" fill="none"/><path d="M8.7 10.5V8.2a3.3 3.3 0 0 1 6.4-1.1" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_ALIGN_LEFT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4.5 4v16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="7" y="7" width="11" height="3.5" rx=".8" fill="black"/><rect x="7" y="13.5" width="6.5" height="3.5" rx=".8" fill="black"/></svg>"#;
pub const ICON_ALIGN_HCENTER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 4v16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="6" y="7" width="12" height="3.5" rx=".8" fill="black"/><rect x="8.5" y="13.5" width="7" height="3.5" rx=".8" fill="black"/></svg>"#;
pub const ICON_ALIGN_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M19.5 4v16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="6" y="7" width="11" height="3.5" rx=".8" fill="black"/><rect x="10.5" y="13.5" width="6.5" height="3.5" rx=".8" fill="black"/></svg>"#;
pub const ICON_ALIGN_TOP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 4.5h16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="7" y="7" width="3.5" height="11" rx=".8" fill="black"/><rect x="13.5" y="7" width="3.5" height="6.5" rx=".8" fill="black"/></svg>"#;
pub const ICON_ALIGN_VCENTER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 12h16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="7" y="6" width="3.5" height="12" rx=".8" fill="black"/><rect x="13.5" y="8.5" width="3.5" height="7" rx=".8" fill="black"/></svg>"#;
pub const ICON_ALIGN_BOTTOM: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 19.5h16" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="7" y="6" width="3.5" height="11" rx=".8" fill="black"/><rect x="13.5" y="10.5" width="3.5" height="6.5" rx=".8" fill="black"/></svg>"#;
pub const ICON_DISTRIBUTE_H: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4.5 5v14M19.5 5v14" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="10" y="7.5" width="4" height="9" rx=".8" fill="black"/></svg>"#;
pub const ICON_DISTRIBUTE_V: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 4.5h14M5 19.5h14" stroke="black" stroke-width="1.5" stroke-linecap="round"/><rect x="7.5" y="10" width="9" height="4" rx=".8" fill="black"/></svg>"#;
pub const ICON_CORNERS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4.5 9.5V6a1.5 1.5 0 0 1 1.5-1.5h3.5M14.5 4.5H18A1.5 1.5 0 0 1 19.5 6v3.5M19.5 14.5V18a1.5 1.5 0 0 1-1.5 1.5h-3.5M9.5 19.5H6A1.5 1.5 0 0 1 4.5 18v-3.5" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_IMAGE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="14" rx="1.5" stroke="black" stroke-width="1.6" fill="none"/><path d="m4.8 17 4.6-5 3.4 3.6 2.3-2.4 4.1 4.1" stroke="black" stroke-width="1.6" fill="none" stroke-linejoin="round"/><circle cx="15.5" cy="9.3" r="1.4" fill="black"/></svg>"#;
pub const ICON_STYLES: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="8" cy="8" r="2.3" fill="black"/><circle cx="16" cy="8" r="2.3" fill="black"/><circle cx="8" cy="16" r="2.3" fill="black"/><circle cx="16" cy="16" r="2.3" fill="black"/></svg>"#;
pub const ICON_DETACH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m10 14.8-2 2a3 3 0 0 1-4.2-4.2l2-2M14 9.2l2-2a3 3 0 0 1 4.2 4.2l-2 2M8.5 3.5v2.5M3.5 8.5H6M15.5 20.5V18M20.5 15.5H18" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_VARIABLE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 3.8 19 7.9v8.2l-7 4.1-7-4.1V7.9z" stroke="black" stroke-width="1.5" fill="none" stroke-linejoin="round"/><circle cx="12" cy="12" r="2" fill="black"/></svg>"#;
pub const ICON_ROTATE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M18.5 12a6.5 6.5 0 1 1-2-4.7M17 3.8v3.9h-3.9" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

/// Edit a paint on the canvas: a gradient line with two end points.
pub const ICON_PAINT_EDIT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6.5 17.5l11-11" stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"/><circle cx="6.5" cy="17.5" r="2.5" fill="black"/><circle cx="17.5" cy="6.5" r="2.5" stroke="black" stroke-width="1.5" fill="none"/></svg>"#;

/// Selection handles, by position on the node's local box (fractions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub const ALL: [Handle; 8] = [Handle::NW, Handle::N, Handle::NE, Handle::E, Handle::SE, Handle::S, Handle::SW, Handle::W];

    /// Position as fractions of width/height.
    pub fn pos(self) -> (f64, f64) {
        match self {
            Handle::NW => (0.0, 0.0),
            Handle::N => (0.5, 0.0),
            Handle::NE => (1.0, 0.0),
            Handle::E => (1.0, 0.5),
            Handle::SE => (1.0, 1.0),
            Handle::S => (0.5, 1.0),
            Handle::SW => (0.0, 1.0),
            Handle::W => (0.0, 0.5),
        }
    }

    pub fn moves_x(self) -> bool {
        self.pos().0 != 0.5
    }

    pub fn moves_y(self) -> bool {
        self.pos().1 != 0.5
    }

    pub fn cursor(self) -> gpui::CursorStyle {
        use gpui::CursorStyle::*;
        match self {
            Handle::N | Handle::S => ResizeUpDown,
            Handle::E | Handle::W => ResizeLeftRight,
            Handle::NW | Handle::SE => ResizeUpLeftDownRight,
            Handle::NE | Handle::SW => ResizeUpRightDownLeft,
        }
    }
}

// Home screen icons.
pub const ICON_CLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" stroke="black" stroke-width="1.6" fill="none"/><path d="M12 7.5V12l3 2" stroke="black" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
pub const ICON_FILE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6.5 3.5h7l4 4v13h-11z" stroke="black" stroke-width="1.6" fill="none" stroke-linejoin="round"/><path d="M13.5 3.5v4h4" stroke="black" stroke-width="1.6" fill="none" stroke-linejoin="round"/></svg>"#;
pub const ICON_FOLDER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3.5 6.5a1.5 1.5 0 0 1 1.5-1.5h4l2 2.5h8a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z" stroke="black" stroke-width="1.6" fill="none" stroke-linejoin="round"/></svg>"#;
pub const ICON_TRASH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l.8 12.5h9.4L17.5 7M10 10.5v6M14 10.5v6" stroke="black" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
pub const ICON_STAR_FILLED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m12 3.8 2.4 5 5.4.7-4 3.8 1 5.4-4.8-2.6-4.8 2.6 1-5.4-4-3.8 5.4-.7z" stroke="black" stroke-width="1.5" fill="black" stroke-linejoin="round"/></svg>"#;
pub const ICON_LINK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M10.5 13.5a3.5 3.5 0 0 0 5 0l3-3a3.5 3.5 0 0 0-5-5l-1 1M13.5 10.5a3.5 3.5 0 0 0-5 0l-3 3a3.5 3.5 0 0 0 5 5l1-1" stroke="black" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
pub const ICON_PLUS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 5.5v13M5.5 12h13" stroke="black" stroke-width="1.7" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_SEARCH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="10.5" cy="10.5" r="5.8" stroke="black" stroke-width="1.6" fill="none"/><path d="m15 15 5 5" stroke="black" stroke-width="1.6" stroke-linecap="round"/></svg>"#;
pub const ICON_GRID: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4.5" y="4.5" width="6" height="6" rx="1" stroke="black" stroke-width="1.5" fill="none"/><rect x="13.5" y="4.5" width="6" height="6" rx="1" stroke="black" stroke-width="1.5" fill="none"/><rect x="4.5" y="13.5" width="6" height="6" rx="1" stroke="black" stroke-width="1.5" fill="none"/><rect x="13.5" y="13.5" width="6" height="6" rx="1" stroke="black" stroke-width="1.5" fill="none"/></svg>"#;
pub const ICON_LIST: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 7h14M5 12h14M5 17h14" stroke="black" stroke-width="1.7" fill="none" stroke-linecap="round"/></svg>"#;
pub const ICON_MORE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="6" cy="12" r="1.6" fill="black"/><circle cx="12" cy="12" r="1.6" fill="black"/><circle cx="18" cy="12" r="1.6" fill="black"/></svg>"#;
