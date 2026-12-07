//! Document-level assets that aren't layers: variable collections,
//! variables and styles (Figma's local variables and paint/text/effect
//! styles). They live beside the node tree, share its id space and change
//! through [`crate::Op::SetAsset`], so they are undoable like everything else.
//!
//! Layers reference them by id (`fill_style_id`, `bound_variables`…); the
//! engine writes the resolved values into the layers' own properties, so
//! the renderer never needs to know about them.

use crate::{Color, Effect, NodeId, Paint, TextCase, TextDecoration};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Asset {
    VariableCollection(VariableCollection),
    Variable(Variable),
    PaintStyle(PaintStyle),
    TextStyle(TypeStyle),
    EffectStyle(EffectStyle),
}

impl Asset {
    pub fn name(&self) -> &str {
        match self {
            Asset::VariableCollection(c) => &c.name,
            Asset::Variable(v) => &v.name,
            Asset::PaintStyle(s) => &s.name,
            Asset::TextStyle(s) => &s.name,
            Asset::EffectStyle(s) => &s.name,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Asset::VariableCollection(_) => "VARIABLE_COLLECTION",
            Asset::Variable(_) => "VARIABLE",
            Asset::PaintStyle(_) => "PAINT_STYLE",
            Asset::TextStyle(_) => "TEXT_STYLE",
            Asset::EffectStyle(_) => "EFFECT_STYLE",
        }
    }

    pub fn is_style(&self) -> bool {
        matches!(self, Asset::PaintStyle(_) | Asset::TextStyle(_) | Asset::EffectStyle(_))
    }
}

/// A mode of a collection (e.g. "Light", "Dark").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    /// Stable id ("1:23"); names can change.
    pub mode_id: String,
    pub name: String,
}

/// A group of variables that share modes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariableCollection {
    pub name: String,
    /// At least one.
    pub modes: Vec<Mode>,
    /// Mode used where no frame sets another one.
    pub default_mode_id: String,
}

impl VariableCollection {
    /// Finds a mode by id or name.
    pub fn mode(&self, id_or_name: &str) -> Option<&Mode> {
        self.modes.iter().find(|m| m.mode_id == id_or_name).or_else(|| self.modes.iter().find(|m| m.name == id_or_name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VariableType {
    Color,
    Float,
    String,
    Boolean,
}

/// A design token: one value per mode of its collection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    /// Slashes group variables, e.g. "color/primary".
    pub name: String,
    pub collection_id: NodeId,
    pub resolved_type: VariableType,
    /// Value per mode id: a literal of `resolved_type` (colors as "#RRGGBB" or
    /// "#RRGGBBAA") or an alias `{"alias": "<variable id>"}`.
    pub values_by_mode: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// The variable an alias value points to.
pub fn alias_of(v: &Value) -> Option<NodeId> {
    v.as_object()?.get("alias")?.as_str()?.parse().ok()
}

/// Checks a literal value against a variable type and returns it in its
/// canonical form (colors as hex strings). Aliases are returned unchanged.
pub fn normalize_value(t: VariableType, v: &Value) -> Result<Value, String> {
    if let Some(a) = alias_of(v) {
        return Ok(serde_json::json!({"alias": a.to_string()}));
    }
    let bad = || format!("{v} is not a valid {t:?} value", t = t);
    match t {
        VariableType::Color => serde_json::from_value::<Color>(v.clone()).map(|c| serde_json::to_value(c).expect("serializable")).map_err(|_| bad()),
        VariableType::Float => v.is_number().then(|| v.clone()).ok_or_else(bad),
        VariableType::String => v.as_str().map(Value::from).ok_or_else(bad),
        VariableType::Boolean => v.as_bool().map(Value::from).ok_or_else(bad),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaintStyle {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub paints: Vec<Paint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectStyle {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub effects: Vec<Effect>,
}

fn default_family() -> String {
    "Inter".into()
}
fn default_size() -> f64 {
    16.0
}
fn default_weight() -> u16 {
    400
}

/// A text style: a complete set of type properties (like Figma's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TypeStyle {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default = "default_family")]
    pub font_family: String,
    #[serde(default = "default_size")]
    pub font_size: f64,
    #[serde(default = "default_weight")]
    pub font_weight: u16,
    #[serde(default)]
    pub italic: bool,
    /// Pixels; null = automatic.
    #[serde(default)]
    pub line_height: Option<f64>,
    #[serde(default)]
    pub letter_spacing: f64,
    #[serde(default)]
    pub paragraph_spacing: f64,
    #[serde(default)]
    pub paragraph_indent: f64,
    #[serde(default)]
    pub text_decoration: TextDecoration,
    #[serde(default)]
    pub text_case: TextCase,
}

/// Layer properties a text style sets.
pub const TEXT_STYLE_KEYS: &[&str] = &[
    "font_family",
    "font_size",
    "font_weight",
    "italic",
    "line_height",
    "letter_spacing",
    "paragraph_spacing",
    "paragraph_indent",
    "text_decoration",
    "text_case",
];

impl TypeStyle {
    /// The layer properties this style sets, as a JSON patch.
    pub fn props(&self) -> serde_json::Map<String, Value> {
        let Value::Object(mut m) = serde_json::to_value(self).expect("serializable") else { unreachable!() };
        m.retain(|k, _| TEXT_STYLE_KEYS.contains(&k.as_str()));
        m
    }
}

/// Style slots of a layer: the property holding the style id, and the
/// layer properties the style sets.
pub const STYLE_SLOTS: &[(&str, &[&str])] = &[
    ("fill_style_id", &["fills"]),
    ("stroke_style_id", &["strokes"]),
    ("effect_style_id", &["effects"]),
    ("text_style_id", TEXT_STYLE_KEYS),
];
