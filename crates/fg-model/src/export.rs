//! Export settings of a layer (Figma's `exportSettings`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ExportFormat {
    #[default]
    Png,
    Jpg,
    Svg,
    Pdf,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [ExportFormat::Png, ExportFormat::Jpg, ExportFormat::Svg, ExportFormat::Pdf];

    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Png => "png",
            ExportFormat::Jpg => "jpg",
            ExportFormat::Svg => "svg",
            ExportFormat::Pdf => "pdf",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Png => "PNG",
            ExportFormat::Jpg => "JPG",
            ExportFormat::Svg => "SVG",
            ExportFormat::Pdf => "PDF",
        }
    }

    /// Whether the format is pixels (and so has a size constraint).
    pub fn is_raster(self) -> bool {
        matches!(self, ExportFormat::Png | ExportFormat::Jpg)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ExportConstraintType {
    /// `value` is a multiplier (2 = 2x).
    #[default]
    Scale,
    /// `value` is the output width in pixels.
    Width,
    /// `value` is the output height in pixels.
    Height,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportConstraint {
    #[serde(rename = "type", default)]
    pub kind: ExportConstraintType,
    pub value: f64,
}

impl Default for ExportConstraint {
    fn default() -> Self {
        Self { kind: ExportConstraintType::Scale, value: 1.0 }
    }
}

/// One export of a layer: format, size constraint and file name suffix.
/// The JSON schema is written by hand to keep it compact.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSetting {
    /// Appended to the layer name in the file name, e.g. "@2x".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    #[serde(default)]
    pub format: ExportFormat,
    /// Raster size (PNG, JPG only). Default 1x.
    #[serde(default)]
    pub constraint: ExportConstraint,
}

impl JsonSchema for ExportSetting {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ExportSetting".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "format": {"enum": ["PNG", "JPG", "SVG", "PDF"]},
                "suffix": {"type": "string", "description": "Appended to the layer name in the file name, e.g. @2x."},
                "constraint": {"type": "object", "description": "PNG/JPG size. Default 1x.", "properties": {
                    "type": {"enum": ["SCALE", "WIDTH", "HEIGHT"]}, "value": {"type": "number"}}}
            },
            "additionalProperties": false
        })
    }
}

impl ExportSetting {
    /// Pixel density for a layer of `width` x `height` (1 for vector formats).
    pub fn scale_for(&self, width: f64, height: f64) -> f64 {
        if !self.format.is_raster() {
            return 1.0;
        }
        let v = self.constraint.value;
        let s = match self.constraint.kind {
            ExportConstraintType::Scale => v,
            ExportConstraintType::Width => v / width.max(1.0),
            ExportConstraintType::Height => v / height.max(1.0),
        };
        if s.is_finite() && s > 0.0 { s } else { 1.0 }
    }

    /// File name: the layer name (sanitized) + suffix + extension.
    pub fn file_name(&self, layer: &str) -> String {
        let clean: String = layer.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c }).collect();
        let clean = clean.trim();
        let base = if clean.is_empty() { "export" } else { clean };
        format!("{base}{}.{}", self.suffix, self.format.ext())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_names() {
        let s: ExportSetting = serde_json::from_str(r#"{"suffix":"@2x","constraint":{"type":"SCALE","value":2}}"#).unwrap();
        assert_eq!((s.format, s.scale_for(10.0, 10.0)), (ExportFormat::Png, 2.0));
        assert_eq!(s.file_name("Hero/Card"), "Hero_Card@2x.png");
        let w: ExportSetting = serde_json::from_str(r#"{"format":"JPG","constraint":{"type":"WIDTH","value":200}}"#).unwrap();
        assert_eq!(w.scale_for(100.0, 50.0), 2.0);
        let svg: ExportSetting = serde_json::from_str(r#"{"format":"SVG"}"#).unwrap();
        assert_eq!((svg.scale_for(100.0, 50.0), svg.file_name("")), (1.0, "export.svg".to_string()));
    }
}
