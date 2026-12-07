//! Neutral dark palette, close to Figma's UI3 dark theme.

pub const BG_PANEL: u32 = 0x2c2c2c;
pub const BG_HOVER: u32 = 0x383838;
pub const BG_FIELD: u32 = 0x353535;
pub const BG_SELECTED: u32 = 0x0d3b5e;
pub const BORDER: u32 = 0x3a3a3a;
pub const TEXT: u32 = 0xe6e6e6;
pub const TEXT_MUTED: u32 = 0x9a9a9a;
pub const ACCENT: u32 = 0x0d99ff;
/// Warnings (e.g. a missing font).
pub const WARNING: u32 = 0xffaf38;
/// Color used to show what agents are doing on the canvas.
pub const AGENT: u32 = 0x9747ff;
/// Components and instances (Figma's purple).
pub const COMPONENT: u32 = 0x9747ff;
pub const TEXT_FRAME_LABEL: u32 = 0x8c8c8c;
pub const FONT: &str = "Inter";

/// UI fonts bundled with the app (Inter, SIL OFL 1.1).
pub const UI_FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/Inter-Bold.ttf"),
];
