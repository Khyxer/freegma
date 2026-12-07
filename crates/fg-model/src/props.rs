//! Node properties. Defined once through a macro that generates:
//! - `Props`: the full property set of a node,
//! - `PropsPatch`: the same fields as `Option`s, used for edits,
//! - `Props::apply`: applies a patch and returns its inverse (for undo).
//!
//! Field doc comments become the JSON schema descriptions agents see.

use crate::Color;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A field present in a patch is a change, even when it's `null`: for
/// optional properties (line_height, the per-corner radii…) `null` means
/// "back to automatic". Plain `Option` would read `null` as "leave as is".
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

macro_rules! props {
    ($( $(#[$m:meta])* $field:ident : $ty:ty = $default:expr ),* $(,)?) => {
        #[derive(Clone, Debug, PartialEq)]
        pub struct Props {
            $( $(#[$m])* pub $field: $ty, )*
        }

        impl Default for Props {
            fn default() -> Self {
                Self { $( $field: $default, )* }
            }
        }

        /// Partial set of node properties. Omitted fields are left unchanged.
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct PropsPatch {
            $(
                $(#[$m])*
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
                pub $field: Option<$ty>,
            )*
        }

        impl Props {
            /// Radii of the four corners (top-left, top-right, bottom-right, bottom-left).
            pub fn corner_radii(&self) -> [f64; 4] {
                let r = self.corner_radius;
                [
                    self.top_left_radius.unwrap_or(r),
                    self.top_right_radius.unwrap_or(r),
                    self.bottom_right_radius.unwrap_or(r),
                    self.bottom_left_radius.unwrap_or(r),
                ]
            }

            /// Applies `patch` and returns the patch that undoes it.
            pub fn apply(&mut self, patch: &PropsPatch) -> PropsPatch {
                let mut inverse = PropsPatch::default();
                $(
                    if let Some(v) = &patch.$field {
                        inverse.$field = Some(std::mem::replace(&mut self.$field, v.clone()));
                    }
                )*
                inverse
            }

            /// Every field, as a patch.
            pub fn to_patch(&self) -> PropsPatch {
                PropsPatch { $( $field: Some(self.$field.clone()), )* }
            }

            /// Fields that differ from `base`, as a patch.
            pub fn diff(&self, base: &Props) -> PropsPatch {
                let mut p = PropsPatch::default();
                $(
                    if self.$field != base.$field {
                        p.$field = Some(self.$field.clone());
                    }
                )*
                p
            }
        }

        impl PropsPatch {
            pub fn is_empty(&self) -> bool {
                true $( && self.$field.is_none() )*
            }

            /// Copies every field set in `other` over `self`.
            pub fn merge(&mut self, other: PropsPatch) {
                $(
                    if other.$field.is_some() {
                        self.$field = other.$field;
                    }
                )*
            }
        }
    };
}

props! {
    /// Layer name shown in the layers panel.
    name: String = String::new(),
    /// Hidden layers are not rendered.
    visible: bool = true,
    /// Locked layers can't be selected on the canvas.
    locked: bool = false,
    /// X position relative to the parent, in pixels.
    x: f64 = 0.0,
    /// Y position relative to the parent, in pixels.
    y: f64 = 0.0,
    /// Width in pixels.
    width: f64 = 100.0,
    /// Height in pixels.
    height: f64 = 100.0,
    /// Rotation in degrees, clockwise, around the layer's center.
    rotation: f64 = 0.0,
    /// Layer opacity, 0..1. Applies to the layer and all its children.
    opacity: f64 = 1.0,
    /// How the layer blends with what's behind it. PASS_THROUGH (groups/frames) lets children blend individually; for other layers it equals NORMAL.
    blend_mode: BlendMode = BlendMode::PassThrough,
    /// Fill paints, bottom to top. A color string like "#FF0000" is accepted as a solid paint.
    fills: Vec<Paint> = Vec::new(),
    /// Stroke paints, bottom to top.
    strokes: Vec<Paint> = Vec::new(),
    /// Shadows and blurs, e.g. [{"type":"DROP_SHADOW","color":"#00000040","offset":{"x":0,"y":4},"radius":8}].
    effects: Vec<Effect> = Vec::new(),
    /// Stroke thickness in pixels.
    stroke_weight: f64 = 1.0,
    /// Where the stroke sits relative to the outline.
    stroke_align: StrokeAlign = StrokeAlign::Inside,
    /// Line ends of open paths.
    stroke_cap: StrokeCap = StrokeCap::None,
    /// How stroke corners are drawn.
    stroke_join: StrokeJoin = StrokeJoin::Miter,
    /// Dashes: alternating dash and gap lengths in pixels, e.g. [4, 4]. Empty = solid.
    dash_pattern: Vec<f64> = Vec::new(),
    /// BOOLEAN_OPERATION only: how the children's shapes combine.
    boolean_operation: BooleanOperation = BooleanOperation::Union,
    /// Masks the layers above it in the same parent to its shape; the mask itself isn't drawn.
    is_mask: bool = false,
    /// Vectors only: the shape's paths.
    vector_paths: Vec<crate::VectorPath> = Vec::new(),
    /// Corner radius in pixels (rectangles and frames). Setting it resets the per-corner radii.
    corner_radius: f64 = 0.0,
    /// Per-corner radii (Figma's topLeftRadius…); null = corner_radius.
    top_left_radius: Option<f64> = None,
    top_right_radius: Option<f64> = None,
    bottom_right_radius: Option<f64> = None,
    bottom_left_radius: Option<f64> = None,
    /// Frames only: hide children outside the frame bounds.
    clips_content: bool = false,
    /// Text only: the text content.
    characters: String = String::new(),
    /// Text only: font family name, e.g. "Inter".
    font_family: String = "Inter".into(),
    /// Text only: font size in pixels.
    font_size: f64 = 16.0,
    /// Text only: font weight, 100..900 (400 regular, 700 bold).
    font_weight: u16 = 400,
    /// Text only: italic style (synthesized when the family has no italic).
    italic: bool = false,
    /// Text only: line height in pixels; null means automatic.
    line_height: Option<f64> = None,
    /// Text only: extra spacing between letters, in pixels.
    letter_spacing: f64 = 0.0,
    /// Text only: extra space after each paragraph (a line ending in a newline), in pixels.
    paragraph_spacing: f64 = 0.0,
    /// Text only: indent of the first line of each paragraph, in pixels.
    paragraph_indent: f64 = 0.0,
    /// Text only: underline or strikethrough.
    text_decoration: crate::TextDecoration = crate::TextDecoration::None,
    /// Text only: shown letter case (the characters themselves don't change).
    text_case: crate::TextCase = crate::TextCase::Original,
    /// Text only: style overrides for character ranges ("mixed styles"): [{"start":0,"end":5,"font_weight":700,"fills":["#FF0000"]}]. start/end are character indices (end exclusive); a range may set font_family, font_size, font_weight, italic, letter_spacing, text_decoration, text_case, fills. Prefer set_text_style to edit them; they follow edits of characters automatically.
    text_style_ranges: Vec<crate::TextStyleRange> = Vec::new(),
    /// Text only: horizontal alignment inside the text box.
    text_align: TextAlign = TextAlign::Left,
    /// Text only: how the text box sizes itself to its content.
    text_auto_resize: TextAutoResize = TextAutoResize::WidthAndHeight,
    /// Frames only: auto layout direction. NONE = children are positioned freely by x/y.
    layout_mode: LayoutMode = LayoutMode::None,
    /// Auto layout: gap between children, in pixels.
    item_spacing: f64 = 0.0,
    /// Auto layout: inner padding, in pixels.
    padding_left: f64 = 0.0,
    padding_right: f64 = 0.0,
    padding_top: f64 = 0.0,
    padding_bottom: f64 = 0.0,
    /// Auto layout: distribution along the layout direction.
    primary_axis_align_items: PrimaryAlign = PrimaryAlign::Min,
    /// Auto layout: alignment across the layout direction.
    counter_axis_align_items: CounterAlign = CounterAlign::Min,
    /// Width behavior. HUG: fit content (auto layout frames, text). FILL: stretch to the auto layout parent. FIXED: use width.
    layout_sizing_horizontal: LayoutSizing = LayoutSizing::Fixed,
    /// Height behavior (see layout_sizing_horizontal).
    layout_sizing_vertical: LayoutSizing = LayoutSizing::Fixed,
    /// Children of auto layout frames: ABSOLUTE opts out of the flow (keeps its x/y).
    layout_positioning: LayoutPositioning = LayoutPositioning::Auto,
    /// Auto layout (HORIZONTAL, fixed width): WRAP flows children onto new rows.
    layout_wrap: LayoutWrap = LayoutWrap::NoWrap,
    /// Auto layout with WRAP: gap between rows, in pixels.
    counter_axis_spacing: f64 = 0.0,
    /// Auto layout with WRAP: AUTO packs rows at the top; SPACE_BETWEEN spreads them.
    counter_axis_align_content: AlignContent = AlignContent::Auto,
    /// Size limits for auto layout frames and their children (null = none).
    min_width: Option<f64> = None,
    max_width: Option<f64> = None,
    min_height: Option<f64> = None,
    max_height: Option<f64> = None,
    /// How the layer follows its frame when the frame is resized (not in auto layout).
    constraints: Constraints = Constraints::default(),
    /// Frames: column/row/grid guides, e.g. [{"pattern":"COLUMNS","count":12,"gutter_size":20,"offset":0,"alignment":"STRETCH"}].
    layout_grids: Vec<LayoutGrid> = Vec::new(),
    /// Pages: ruler guides, e.g. [{"axis":"X","offset":120}] (X = vertical line at x = offset).
    guides: Vec<Guide> = Vec::new(),
    /// Instances only: the main component they mirror. Changing it swaps the instance to another component.
    component_id: Option<crate::NodeId> = None,
    /// Inside instances (managed by Freegma): the node in the main component this layer mirrors.
    component_source: Option<crate::NodeId> = None,
    /// Inside instances (managed by Freegma): properties changed locally, which component updates won't overwrite.
    overridden: Vec<String> = Vec::new(),
    /// Components and component sets: properties exposed to instances (managed via add_component_property).
    component_properties: Vec<ComponentProperty> = Vec::new(),
    /// Paint style that sets fills (see list_styles).
    fill_style_id: Option<crate::NodeId> = None,
    /// Paint style that sets strokes.
    stroke_style_id: Option<crate::NodeId> = None,
    /// Effect style that sets effects.
    effect_style_id: Option<crate::NodeId> = None,
    /// Text only: text style that sets the font properties.
    text_style_id: Option<crate::NodeId> = None,
    /// Variables bound to properties (see bind_variable), e.g. {"fills.0": "1:5", "item_spacing": "1:6"}.
    bound_variables: std::collections::BTreeMap<String, crate::NodeId> = Default::default(),
    /// Exports (Figma exportSettings): [{"format":"PNG","suffix":"@2x","constraint":{"type":"SCALE","value":2}}]. Formats PNG, JPG, SVG, PDF; constraint SCALE, WIDTH or HEIGHT.
    export_settings: Vec<crate::ExportSetting> = Vec::new(),
    /// Variable mode per collection for this layer and its children, e.g. {"Theme": "Dark"}.
    explicit_variable_modes: std::collections::BTreeMap<String, String> = Default::default(),
}

/// A property a component exposes to its instances, bound to a layer by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ComponentProperty {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ComponentPropertyKind,
    /// Name of the layer (inside the component) the property controls.
    pub layer: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ComponentPropertyKind {
    /// The layer's text (`characters`).
    Text,
    /// Whether the layer is shown (`visible`).
    Boolean,
    /// Which component a nested instance uses (`component_id`).
    InstanceSwap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LayoutMode {
    None,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PrimaryAlign {
    Min,
    Center,
    Max,
    SpaceBetween,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CounterAlign {
    Min,
    Center,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LayoutSizing {
    Fixed,
    Hug,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LayoutPositioning {
    Auto,
    Absolute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LayoutWrap {
    NoWrap,
    Wrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AlignContent {
    Auto,
    SpaceBetween,
}

/// Figma's ConstraintType: MIN = left/top, MAX = right/bottom, STRETCH = both, SCALE = proportional.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConstraintType {
    #[default]
    Min,
    Center,
    Max,
    Stretch,
    Scale,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Constraints {
    #[serde(default)]
    pub horizontal: ConstraintType,
    #[serde(default)]
    pub vertical: ConstraintType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GridPattern {
    Columns,
    Rows,
    Grid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GridAlignment {
    Min,
    Max,
    Center,
    #[default]
    Stretch,
}

/// Guide axis: X is a vertical line (constant x), Y a horizontal one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum GuideAxis {
    #[default]
    X,
    Y,
}

/// A ruler guide of a page (Figma's Guide).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Guide {
    pub axis: GuideAxis,
    pub offset: f64,
}

fn default_grid_color() -> Color {
    Color { r: 1.0, g: 0.0, b: 0.0, a: 0.1 }
}
fn default_grid_count() -> u32 {
    5
}
fn default_grid_size() -> f64 {
    10.0
}
fn default_gutter() -> f64 {
    20.0
}

/// A layout grid of a frame (Figma's LayoutGrid). COLUMNS/ROWS: `count` bands
/// separated by `gutter_size`; with STRETCH they fill the frame minus `offset`
/// on both sides, otherwise each is `section_size` wide and aligned MIN/CENTER/MAX
/// (offset from that side). GRID: square cells of `section_size`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayoutGrid {
    pub pattern: GridPattern,
    #[serde(default = "default_grid_size")]
    pub section_size: f64,
    #[serde(default = "default_grid_count")]
    pub count: u32,
    #[serde(default = "default_gutter")]
    pub gutter_size: f64,
    #[serde(default)]
    pub offset: f64,
    #[serde(default)]
    pub alignment: GridAlignment,
    #[serde(default = "default_grid_color")]
    pub color: Color,
    #[serde(default = "yes")]
    pub visible: bool,
}

impl LayoutGrid {
    /// Bands (start, size) along one axis of a frame of length `len`:
    /// columns for COLUMNS (x), rows for ROWS (y), cells for GRID.
    pub fn bands(&self, len: f64) -> Vec<(f64, f64)> {
        if self.pattern == GridPattern::Grid {
            let s = self.section_size.max(1.0);
            let n = (len / s).ceil().min(2000.0) as usize;
            return (0..n).map(|i| (i as f64 * s, s)).collect();
        }
        let n = self.count.clamp(1, 1000) as usize;
        let gutters = self.gutter_size * (n - 1) as f64;
        let (start, size) = match self.alignment {
            GridAlignment::Stretch => (self.offset, ((len - 2.0 * self.offset - gutters) / n as f64).max(0.0)),
            a => {
                let total = self.section_size * n as f64 + gutters;
                let start = match a {
                    GridAlignment::Min => self.offset,
                    GridAlignment::Max => len - self.offset - total,
                    _ => (len - total) / 2.0,
                };
                (start, self.section_size)
            }
        };
        (0..n).map(|i| (start + i as f64 * (size + self.gutter_size), size)).collect()
    }
}

/// How a shape is painted. The JSON schema is written by hand (below) to keep it compact.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Paint {
    Solid {
        color: Color,
        /// Paint opacity, 0..1, multiplied with the color's alpha.
        #[serde(default = "one", skip_serializing_if = "is_one")]
        opacity: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
    },
    /// Linear gradient: along the gradient-space x axis, from (0, 0.5) to (1, 0.5).
    GradientLinear(Gradient),
    /// Radial gradient: centered at (0.5, 0.5) in gradient space, radius 0.5.
    GradientRadial(Gradient),
    /// Angular (conic) gradient around (0.5, 0.5) in gradient space, clockwise from the +x axis.
    GradientAngular(Gradient),
    /// Diamond gradient around (0.5, 0.5) in gradient space, reaching 1 at the box edges.
    GradientDiamond(Gradient),
    /// Image fill (see `add_image`).
    Image(ImagePaint),
}

/// How an image fills its layer (Figma's `ScaleMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScaleMode {
    /// Cover the layer, cropping the overflow (keeps proportions).
    #[default]
    Fill,
    /// Fit inside the layer (keeps proportions, may leave empty space).
    Fit,
    /// Place the image with `image_transform`.
    Crop,
    /// Repeat the image at its natural size times `scaling_factor`.
    Tile,
}

/// Image paint data, following Figma's plugin API.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagePaint {
    /// Hash of an image in the document (returned by add_image).
    pub image_hash: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub scale_mode: ScaleMode,
    /// CROP only: maps the layer's box (0..1) to the image's box (0..1). Identity shows the whole image stretched.
    #[serde(default = "identity", skip_serializing_if = "is_identity")]
    pub image_transform: Transform,
    /// TILE only: size of each tile relative to the image's natural size.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub scaling_factor: f64,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f64,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl ImagePaint {
    pub fn new(image_hash: String) -> Self {
        Self { image_hash, scale_mode: ScaleMode::Fill, image_transform: IDENTITY, scaling_factor: 1.0, opacity: 1.0, visible: true }
    }
}

/// 2x3 affine matrix `[[a, c, e], [b, d, f]]` (Figma's `Transform`).
pub type Transform = [[f64; 3]; 2];

pub const IDENTITY: Transform = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

/// Gradient paint data, following Figma's plugin API.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gradient {
    /// Color stops, positions 0..1 along the gradient.
    pub gradient_stops: Vec<ColorStop>,
    /// Maps the layer's normalized box (0..1 on both axes) to gradient space. Identity: left to right.
    /// Top to bottom: [[0,1,0],[-1,0,1]]. Bottom to top: [[0,-1,1],[1,0,0]]. Right to left: [[-1,0,1],[0,-1,1]].
    #[serde(default = "identity", skip_serializing_if = "is_identity")]
    pub gradient_transform: Transform,
    /// Paint opacity, 0..1.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f64,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColorStop {
    /// Position along the gradient, 0..1.
    pub position: f64,
    pub color: Color,
}

fn identity() -> Transform {
    IDENTITY
}
fn is_identity(t: &Transform) -> bool {
    *t == IDENTITY
}
fn one() -> f64 {
    1.0
}
fn is_one(v: &f64) -> bool {
    *v == 1.0
}
fn yes() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

impl Paint {
    pub fn solid(color: Color) -> Self {
        Paint::Solid { color, opacity: 1.0, visible: true }
    }

    pub fn is_visible(&self) -> bool {
        match self {
            Paint::Solid { visible, .. } => *visible,
            Paint::GradientLinear(g) | Paint::GradientRadial(g) | Paint::GradientAngular(g) | Paint::GradientDiamond(g) => g.visible,
            Paint::Image(i) => i.visible,
        }
    }

    pub fn image(&self) -> Option<&ImagePaint> {
        match self {
            Paint::Image(i) => Some(i),
            _ => None,
        }
    }

    pub fn gradient(&self) -> Option<&Gradient> {
        match self {
            Paint::Solid { .. } | Paint::Image(_) => None,
            Paint::GradientLinear(g) | Paint::GradientRadial(g) | Paint::GradientAngular(g) | Paint::GradientDiamond(g) => Some(g),
        }
    }

    pub fn gradient_mut(&mut self) -> Option<&mut Gradient> {
        match self {
            Paint::Solid { .. } | Paint::Image(_) => None,
            Paint::GradientLinear(g) | Paint::GradientRadial(g) | Paint::GradientAngular(g) | Paint::GradientDiamond(g) => Some(g),
        }
    }

    /// Figma's paint type name ("SOLID", "GRADIENT_LINEAR", ...).
    pub fn type_name(&self) -> &'static str {
        match self {
            Paint::Solid { .. } => "SOLID",
            Paint::GradientLinear(_) => "GRADIENT_LINEAR",
            Paint::GradientRadial(_) => "GRADIENT_RADIAL",
            Paint::GradientAngular(_) => "GRADIENT_ANGULAR",
            Paint::GradientDiamond(_) => "GRADIENT_DIAMOND",
            Paint::Image(_) => "IMAGE",
        }
    }

    pub fn opacity(&self) -> f64 {
        match self {
            Paint::Solid { opacity, .. } => *opacity,
            Paint::Image(i) => i.opacity,
            _ => self.gradient().map_or(1.0, |g| g.opacity),
        }
    }

    pub fn set_opacity(&mut self, v: f64) {
        match self {
            Paint::Solid { opacity, .. } => *opacity = v,
            Paint::Image(i) => i.opacity = v,
            _ => {
                if let Some(g) = self.gradient_mut() {
                    g.opacity = v;
                }
            }
        }
    }

    pub fn set_visible(&mut self, v: bool) {
        match self {
            Paint::Solid { visible, .. } => *visible = v,
            Paint::Image(i) => i.visible = v,
            _ => {
                if let Some(g) = self.gradient_mut() {
                    g.visible = v;
                }
            }
        }
    }

    /// A representative color: the solid color or the first gradient stop.
    pub fn primary_color(&self) -> Color {
        match self {
            Paint::Solid { color, .. } => *color,
            Paint::Image(_) => Color::from_hex_u32(0xB3B3B3),
            _ => self.gradient().and_then(|g| g.gradient_stops.first()).map_or(Color::BLACK, |s| s.color),
        }
    }

    /// Converts to another paint type (by Figma name), keeping colors and opacity.
    /// IMAGE needs an image, so it isn't a conversion target.
    pub fn convert(&self, type_name: &str) -> Option<Paint> {
        let (opacity, visible) = (self.opacity(), self.is_visible());
        let gradient = || match self.gradient() {
            Some(g) => g.clone(),
            None => {
                let c = self.primary_color();
                Gradient {
                    gradient_stops: vec![ColorStop { position: 0.0, color: c }, ColorStop { position: 1.0, color: c.with_alpha(0.0) }],
                    gradient_transform: IDENTITY,
                    opacity,
                    visible,
                }
            }
        };
        Some(match type_name {
            "SOLID" => Paint::Solid { color: self.primary_color(), opacity, visible },
            "GRADIENT_LINEAR" => Paint::GradientLinear(gradient()),
            "GRADIENT_RADIAL" => Paint::GradientRadial(gradient()),
            "GRADIENT_ANGULAR" => Paint::GradientAngular(gradient()),
            "GRADIENT_DIAMOND" => Paint::GradientDiamond(gradient()),
            _ => return None,
        })
    }
}

impl JsonSchema for Paint {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Paint".into()
    }

    fn json_schema(g: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let color = g.subschema_for::<Color>();
        let stop = g.subschema_for::<ColorStop>();
        schemars::json_schema!({
            "description": "A paint: a hex color string (solid), or an object.",
            "anyOf": [
                color,
                {
                    "type": "object",
                    "properties": {
                        "type": {"const": "SOLID"},
                        "color": color,
                        "opacity": {"type": "number", "description": "0..1, multiplied with the color's alpha. Default 1."},
                        "visible": {"type": "boolean"}
                    },
                    "required": ["type", "color"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "description": "Gradient. In gradient space, LINEAR goes from (0,0.5) to (1,0.5); RADIAL, ANGULAR (clockwise from +x) and DIAMOND are centered at (0.5,0.5) and reach the last stop at distance 0.5.",
                    "properties": {
                        "type": {"enum": ["GRADIENT_LINEAR", "GRADIENT_RADIAL", "GRADIENT_ANGULAR", "GRADIENT_DIAMOND"]},
                        "gradient_stops": {"type": "array", "items": stop},
                        "gradient_transform": {
                            "type": "array",
                            "description": "2x3 matrix [[a,c,e],[b,d,f]] mapping the layer's box (0..1 on both axes) to gradient space. Default identity [[1,0,0],[0,1,0]] (left to right). Top to bottom: [[0,1,0],[-1,0,1]]. Right to left: [[-1,0,1],[0,-1,1]]. Bottom to top: [[0,-1,1],[1,0,0]]."
                        },
                        "opacity": {"type": "number", "description": "0..1. Default 1."},
                        "visible": {"type": "boolean"}
                    },
                    "required": ["type", "gradient_stops"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "description": "Image fill. Get image_hash from add_image (or use create_image).",
                    "properties": {
                        "type": {"const": "IMAGE"},
                        "image_hash": {"type": "string"},
                        "scale_mode": {"enum": ["FILL", "FIT", "CROP", "TILE"], "description": "FILL (default): cover, cropping overflow. FIT: contain. CROP: placed by image_transform. TILE: repeat at natural size x scaling_factor."},
                        "image_transform": {"type": "array", "description": "CROP only: [[a,c,e],[b,d,f]] mapping the layer's box (0..1) to the image's box (0..1)."},
                        "scaling_factor": {"type": "number", "description": "TILE only. Default 1."},
                        "opacity": {"type": "number"},
                        "visible": {"type": "boolean"}
                    },
                    "required": ["type", "image_hash"],
                    "additionalProperties": false
                }
            ]
        })
    }
}

// Accept both the tagged object and a bare color string ("#FF0000").
impl<'de> Deserialize<'de> for Paint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
        enum Tagged {
            Solid {
                color: Color,
                #[serde(default = "one")]
                opacity: f64,
                #[serde(default = "yes")]
                visible: bool,
            },
            GradientLinear(Gradient),
            GradientRadial(Gradient),
            GradientAngular(Gradient),
            GradientDiamond(Gradient),
            Image(ImagePaint),
        }
        let v = serde_json::Value::deserialize(d)?;
        if let serde_json::Value::String(s) = &v {
            return s.parse().map(Paint::solid).map_err(serde::de::Error::custom);
        }
        let hint = "use a color string like \"#FF0000\" or an object like {\"type\":\"SOLID\",\"color\":\"#FF0000\"} or \
             {\"type\":\"GRADIENT_LINEAR\",\"gradient_stops\":[{\"position\":0,\"color\":\"#FF0000\"},{\"position\":1,\"color\":\"#0000FF\"}]}";
        let t = Tagged::deserialize(v).map_err(|e| serde::de::Error::custom(format!("invalid paint ({e}): {hint}")))?;
        Ok(match t {
            Tagged::Solid { color, opacity, visible } => Paint::Solid { color, opacity, visible },
            Tagged::GradientLinear(g) => Paint::GradientLinear(g),
            Tagged::GradientRadial(g) => Paint::GradientRadial(g),
            Tagged::GradientAngular(g) => Paint::GradientAngular(g),
            Tagged::GradientDiamond(g) => Paint::GradientDiamond(g),
            Tagged::Image(i) => Paint::Image(i),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vector {
    pub x: f64,
    pub y: f64,
}

fn shadow_color() -> Color {
    Color { r: 0.0, g: 0.0, b: 0.0, a: 0.25 }
}
fn shadow_offset() -> Vector {
    Vector { x: 0.0, y: 4.0 }
}
fn four() -> f64 {
    4.0
}

/// A visual effect (Figma's `Effect`). Shadow offsets are in page space (they don't rotate with the layer).
/// The JSON schema is written by hand (below) to keep it compact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub enum Effect {
    /// Shadow cast behind the layer, shaped by its content.
    DropShadow {
        /// Shadow color; its alpha is the shadow strength. Default "#00000040".
        #[serde(default = "shadow_color")]
        color: Color,
        /// Default {"x":0,"y":4}.
        #[serde(default = "shadow_offset")]
        offset: Vector,
        /// Blur radius in pixels (like CSS box-shadow blur). Default 4.
        #[serde(default = "four")]
        radius: f64,
        /// Grows (or shrinks, if negative) the shadow shape. Shapes only (not text or groups).
        #[serde(default, skip_serializing_if = "is_zero")]
        spread: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
    },
    /// Shadow inside the layer's shape, above its fills. Shapes and frames only.
    InnerShadow {
        #[serde(default = "shadow_color")]
        color: Color,
        #[serde(default = "shadow_offset")]
        offset: Vector,
        #[serde(default = "four")]
        radius: f64,
        #[serde(default, skip_serializing_if = "is_zero")]
        spread: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
    },
    /// Blurs the layer itself (and its children).
    LayerBlur {
        #[serde(default = "four")]
        radius: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
    },
    /// Blurs what's behind the layer, inside its shape (frosted glass). Stored and exported, not rendered yet.
    BackgroundBlur {
        #[serde(default = "four")]
        radius: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
    },
}

impl JsonSchema for Effect {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Effect".into()
    }

    fn json_schema(g: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let color = g.subschema_for::<Color>();
        let vector = g.subschema_for::<Vector>();
        schemars::json_schema!({
            "type": "object",
            "description": "DROP_SHADOW: behind the layer, shaped by its content. INNER_SHADOW: inside the shape, above fills. LAYER_BLUR: blurs the layer. BACKGROUND_BLUR: blurs what's behind (stored, not rendered yet). Shadow defaults: color \"#00000040\", offset {\"x\":0,\"y\":4}; offsets are in page space.",
            "properties": {
                "type": {"enum": ["DROP_SHADOW", "INNER_SHADOW", "LAYER_BLUR", "BACKGROUND_BLUR"]},
                "radius": {"type": "number", "description": "Blur radius in px (CSS blur convention). Default 4."},
                "color": color,
                "offset": vector,
                "spread": {"type": "number", "description": "Shadows only: grows/shrinks the shadow shape (not for text or groups). Default 0."},
                "visible": {"type": "boolean"}
            },
            "required": ["type"],
            "additionalProperties": false
        })
    }
}

impl Effect {
    pub fn is_visible(&self) -> bool {
        match self {
            Effect::DropShadow { visible, .. }
            | Effect::InnerShadow { visible, .. }
            | Effect::LayerBlur { visible, .. }
            | Effect::BackgroundBlur { visible, .. } => *visible,
        }
    }

    pub fn set_visible(&mut self, v: bool) {
        match self {
            Effect::DropShadow { visible, .. }
            | Effect::InnerShadow { visible, .. }
            | Effect::LayerBlur { visible, .. }
            | Effect::BackgroundBlur { visible, .. } => *visible = v,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Effect::DropShadow { .. } => "DROP_SHADOW",
            Effect::InnerShadow { .. } => "INNER_SHADOW",
            Effect::LayerBlur { .. } => "LAYER_BLUR",
            Effect::BackgroundBlur { .. } => "BACKGROUND_BLUR",
        }
    }

    pub fn radius(&self) -> f64 {
        match self {
            Effect::DropShadow { radius, .. }
            | Effect::InnerShadow { radius, .. }
            | Effect::LayerBlur { radius, .. }
            | Effect::BackgroundBlur { radius, .. } => *radius,
        }
    }

    /// The default effect of a type (by Figma name).
    pub fn default_of(type_name: &str) -> Option<Effect> {
        let (color, offset, radius) = (shadow_color(), shadow_offset(), 4.0);
        Some(match type_name {
            "DROP_SHADOW" => Effect::DropShadow { color, offset, radius, spread: 0.0, visible: true },
            "INNER_SHADOW" => Effect::InnerShadow { color, offset, radius, spread: 0.0, visible: true },
            "LAYER_BLUR" => Effect::LayerBlur { radius, visible: true },
            "BACKGROUND_BLUR" => Effect::BackgroundBlur { radius, visible: true },
            _ => return None,
        })
    }

    /// Converts to another effect type (by Figma name), keeping shared fields.
    pub fn convert(&self, type_name: &str) -> Option<Effect> {
        let mut out = Effect::default_of(type_name)?;
        let visible = self.is_visible();
        match (self, &mut out) {
            (
                Effect::DropShadow { color, offset, radius, spread, .. } | Effect::InnerShadow { color, offset, radius, spread, .. },
                Effect::DropShadow { color: c, offset: o, radius: r, spread: s, .. } | Effect::InnerShadow { color: c, offset: o, radius: r, spread: s, .. },
            ) => {
                (*c, *o, *r, *s) = (*color, *offset, *radius, *spread);
            }
            (_, Effect::DropShadow { radius: r, .. } | Effect::InnerShadow { radius: r, .. } | Effect::LayerBlur { radius: r, .. } | Effect::BackgroundBlur { radius: r, .. }) => {
                *r = self.radius();
            }
        }
        out.set_visible(visible);
        Some(out)
    }

    /// How far outside the layer's box this effect can paint, in page units.
    pub fn outset(&self) -> f64 {
        match self {
            Effect::DropShadow { offset, radius, spread, visible: true, .. } => {
                offset.x.abs().max(offset.y.abs()) + radius * 1.5 + spread.max(0.0)
            }
            Effect::LayerBlur { radius, visible: true } => radius * 1.5,
            _ => 0.0,
        }
    }
}

/// Figma's blend modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlendMode {
    PassThrough,
    Normal,
    Darken,
    Multiply,
    /// Approximated with MULTIPLY when rendering.
    LinearBurn,
    ColorBurn,
    Lighten,
    Screen,
    LinearDodge,
    ColorDodge,
    Overlay,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [BlendMode; 19] = [
        BlendMode::PassThrough,
        BlendMode::Normal,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::LinearBurn,
        BlendMode::ColorBurn,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::LinearDodge,
        BlendMode::ColorDodge,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    /// Name for the UI ("Pass through", "Multiply", ...).
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::PassThrough => "Pass through",
            BlendMode::Normal => "Normal",
            BlendMode::Darken => "Darken",
            BlendMode::Multiply => "Multiply",
            BlendMode::LinearBurn => "Linear burn",
            BlendMode::ColorBurn => "Color burn",
            BlendMode::Lighten => "Lighten",
            BlendMode::Screen => "Screen",
            BlendMode::LinearDodge => "Linear dodge",
            BlendMode::ColorDodge => "Color dodge",
            BlendMode::Overlay => "Overlay",
            BlendMode::SoftLight => "Soft light",
            BlendMode::HardLight => "Hard light",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::Hue => "Hue",
            BlendMode::Saturation => "Saturation",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosity",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BooleanOperation {
    /// Everything covered by any child.
    Union,
    /// The bottom child minus all the others.
    Subtract,
    /// Only what every child covers.
    Intersect,
    /// What an odd number of children cover.
    Exclude,
}

impl BooleanOperation {
    pub fn label(self) -> &'static str {
        match self {
            BooleanOperation::Union => "Union",
            BooleanOperation::Subtract => "Subtract",
            BooleanOperation::Intersect => "Intersect",
            BooleanOperation::Exclude => "Exclude",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StrokeCap {
    None,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StrokeJoin {
    Miter,
    Bevel,
    Round,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StrokeAlign {
    Inside,
    Center,
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TextAutoResize {
    /// Box grows in both directions to fit the text (no wrapping).
    WidthAndHeight,
    /// Fixed width, text wraps, height grows to fit.
    Height,
    /// Fixed size; text may overflow.
    None,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_returns_inverse() {
        let mut p = Props::default();
        let before = p.clone();
        let patch = PropsPatch { x: Some(10.0), name: Some("A".into()), ..Default::default() };
        let inv = p.apply(&patch);
        assert_eq!(p.x, 10.0);
        p.apply(&inv);
        assert_eq!(p, before);
    }

    #[test]
    fn paint_accepts_hex_string() {
        let fills: Vec<Paint> = serde_json::from_str(r##"["#ff0000", {"type":"SOLID","color":"#00ff00","opacity":0.5}]"##).unwrap();
        assert_eq!(fills[0], Paint::solid("#FF0000".parse().unwrap()));
        assert!(matches!(fills[1], Paint::Solid { opacity, .. } if opacity == 0.5));
    }

    #[test]
    fn gradients_and_effects_roundtrip() {
        let json = r##"[{"type":"GRADIENT_LINEAR","gradient_stops":[{"position":0,"color":"#FF0000"},{"position":1,"color":"#0000FF"}]},
            {"type":"GRADIENT_RADIAL","gradient_stops":[],"gradient_transform":[[0,1,0],[-1,0,1]],"opacity":0.5}]"##;
        let fills: Vec<Paint> = serde_json::from_str(json).unwrap();
        assert!(matches!(&fills[0], Paint::GradientLinear(g) if g.gradient_transform == IDENTITY && g.gradient_stops.len() == 2));
        let back: Vec<Paint> = serde_json::from_value(serde_json::to_value(&fills).unwrap()).unwrap();
        assert_eq!(back, fills);
        assert!(serde_json::from_str::<Paint>(r#"{"type":"GRADIENT_LINEAR","gradient_stops":[],"stops":[]}"#).is_err());

        let effects: Vec<Effect> = serde_json::from_str(r##"[{"type":"DROP_SHADOW"},{"type":"LAYER_BLUR","radius":10}]"##).unwrap();
        assert_eq!(effects[0], Effect::default_of("DROP_SHADOW").unwrap());
        assert_eq!(serde_json::to_string(&effects[0]).unwrap(), r##"{"type":"DROP_SHADOW","color":"#00000040","offset":{"x":0.0,"y":4.0},"radius":4.0}"##);
        assert!(serde_json::from_str::<Effect>(r#"{"type":"DROP_SHADOW","blur":3}"#).is_err());
    }

    #[test]
    fn patch_rejects_unknown_fields() {
        assert!(serde_json::from_str::<PropsPatch>(r#"{"widht": 10}"#).is_err());
    }
}
