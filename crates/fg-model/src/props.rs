//! Node properties. Defined once through a macro that generates:
//! - `Props`: the full property set of a node,
//! - `PropsPatch`: the same fields as `Option`s, used for edits,
//! - `Props::apply`: applies a patch and returns its inverse (for undo).
//!
//! Field doc comments become the JSON schema descriptions agents see.

use crate::Color;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub $field: Option<$ty>,
            )*
        }

        impl Props {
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
    /// Fill paints, bottom to top. A color string like "#FF0000" is accepted as a solid paint.
    fills: Vec<Paint> = Vec::new(),
    /// Stroke paints, bottom to top.
    strokes: Vec<Paint> = Vec::new(),
    /// Stroke thickness in pixels.
    stroke_weight: f64 = 1.0,
    /// Where the stroke sits relative to the outline.
    stroke_align: StrokeAlign = StrokeAlign::Inside,
    /// Corner radius in pixels (rectangles and frames).
    corner_radius: f64 = 0.0,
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
    /// Text only: line height in pixels; null means automatic.
    line_height: Option<f64> = None,
    /// Text only: extra spacing between letters, in pixels.
    letter_spacing: f64 = 0.0,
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
    /// Instances only: the main component they mirror. Changing it swaps the instance to another component.
    component_id: Option<crate::NodeId> = None,
    /// Inside instances (managed by Freegma): the node in the main component this layer mirrors.
    component_source: Option<crate::NodeId> = None,
    /// Inside instances (managed by Freegma): properties changed locally, which component updates won't overwrite.
    overridden: Vec<String> = Vec::new(),
    /// Components and component sets: properties exposed to instances (managed via add_component_property).
    component_properties: Vec<ComponentProperty> = Vec::new(),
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

/// How a shape is painted.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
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

impl Paint {
    pub fn solid(color: Color) -> Self {
        Paint::Solid { color, opacity: 1.0, visible: true }
    }

    pub fn is_visible(&self) -> bool {
        match self {
            Paint::Solid { visible, .. } => *visible,
        }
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
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Hex(Color),
            Tagged(Tagged),
        }
        match Repr::deserialize(d).map_err(|_| {
            serde::de::Error::custom(
                "invalid paint: use a color string like \"#FF0000\" or {\"type\":\"SOLID\",\"color\":\"#FF0000\"}",
            )
        })? {
            Repr::Hex(color) => Ok(Paint::solid(color)),
            Repr::Tagged(Tagged::Solid { color, opacity, visible }) => Ok(Paint::Solid { color, opacity, visible }),
        }
    }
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
    fn patch_rejects_unknown_fields() {
        assert!(serde_json::from_str::<PropsPatch>(r#"{"widht": 10}"#).is_err());
    }
}
