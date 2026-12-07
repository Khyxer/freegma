//! Freegma document model.
//!
//! A document is a tree: `Document` root → `Page`s → layers (frames, shapes,
//! text...). Every change goes through an [`Op`]; applying an op returns its
//! inverse, which is how undo/redo, transactions and (later) multiplayer work.

pub mod assets;
mod color;
mod document;
pub mod export;
mod images;
mod ops;
mod props;
pub mod text_style;
mod vector;

pub use assets::{Asset, VariableType};
pub use color::Color;
pub use document::{Document, DocumentError, Node, NodeData};
pub use images::{ImageAsset, MAX_IMAGE_SIDE, sample_png};
pub use export::{ExportConstraintType, ExportConstraint, ExportFormat, ExportSetting};
pub use ops::Op;
pub use text_style::{TextCase, TextDecoration, TextStyle, TextStyleRange};
pub use vector::{VectorPath, WindingRule, has_open_subpath, parse_paths, path_to_svg, paths_bounds};
pub use props::{
    AlignContent, ConstraintType, Constraints, GridAlignment, GridPattern, Guide, GuideAxis, LayoutGrid, LayoutWrap, BlendMode, ColorStop, IDENTITY, ImagePaint, ScaleMode, ComponentProperty, Effect, Gradient, Transform, Vector, ComponentPropertyKind, CounterAlign, LayoutMode, LayoutPositioning, LayoutSizing, Paint, PrimaryAlign, Props, PropsPatch, BooleanOperation, StrokeAlign, StrokeCap, StrokeJoin, TextAlign,
    TextAutoResize,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Globally unique node id: `client:sequence`, written as `"1:23"`.
///
/// `client` identifies who created the node (each editing session gets its
/// own), so ids never collide when several clients edit the same document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId {
    pub client: u32,
    pub seq: u32,
}

impl NodeId {
    pub const ROOT: NodeId = NodeId { client: 0, seq: 0 };

    pub const fn new(client: u32, seq: u32) -> Self {
        Self { client, seq }
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.client, self.seq)
    }
}

impl FromStr for NodeId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (c, q) = s.split_once(':').ok_or_else(|| format!("invalid node id '{s}', expected 'client:seq' like '1:23'"))?;
        Ok(Self {
            client: c.trim().parse().map_err(|_| format!("invalid node id '{s}'"))?,
            seq: q.trim().parse().map_err(|_| format!("invalid node id '{s}'"))?,
        })
    }
}

impl Serialize for NodeId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for NodeId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for NodeId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "NodeId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^\\d+:\\d+$",
            "description": "Node id, e.g. \"1:23\""
        })
    }
}

/// What a node is. Determines how it renders and which properties matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NodeKind {
    Document,
    Page,
    /// Container with its own fill/stroke; clips its children by default.
    Frame,
    /// Logical container without visuals of its own.
    Group,
    /// Main component: a frame whose content is mirrored by its instances.
    Component,
    /// Set of variant components (children are COMPONENTs named like "size=lg, state=hover").
    ComponentSet,
    /// Copy of a component that stays in sync with it (except overridden properties).
    Instance,
    Rectangle,
    Ellipse,
    Text,
    /// Free-form shape made of `vector_paths` (pen tool, icons, flattened shapes).
    Vector,
    /// Combines its children's shapes (union, subtract, intersect, exclude) into one shape
    /// painted with its own fills and strokes.
    BooleanOperation,
}

impl NodeKind {
    pub fn is_container(self) -> bool {
        matches!(self, NodeKind::Document | NodeKind::Page | NodeKind::Group | NodeKind::BooleanOperation) || self.is_frame_like()
    }

    /// Frames, components and instances: boxes with visuals, clipping and auto layout.
    pub fn is_frame_like(self) -> bool {
        matches!(self, NodeKind::Frame | NodeKind::Component | NodeKind::Instance | NodeKind::ComponentSet)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Document => "DOCUMENT",
            NodeKind::Page => "PAGE",
            NodeKind::Frame => "FRAME",
            NodeKind::Group => "GROUP",
            NodeKind::Component => "COMPONENT",
            NodeKind::Instance => "INSTANCE",
            NodeKind::ComponentSet => "COMPONENT_SET",
            NodeKind::Rectangle => "RECTANGLE",
            NodeKind::Ellipse => "ELLIPSE",
            NodeKind::Text => "TEXT",
            NodeKind::Vector => "VECTOR",
            NodeKind::BooleanOperation => "BOOLEAN_OPERATION",
        }
    }

    /// Default properties for a freshly created node of this kind, matching
    /// what a designer would expect from the corresponding tool.
    pub fn default_props(self) -> Props {
        let mut p = Props::default();
        match self {
            NodeKind::Document => p.name = "Document".into(),
            NodeKind::Page => p.name = "Page".into(),
            NodeKind::Frame => {
                p.name = "Frame".into();
                p.fills = vec![Paint::solid(Color::WHITE)];
                p.clips_content = true;
            }
            NodeKind::Group => p.name = "Group".into(),
            NodeKind::Component => {
                p.name = "Component".into();
                p.fills = vec![Paint::solid(Color::WHITE)];
                p.clips_content = true;
            }
            NodeKind::ComponentSet => {
                p.name = "Component set".into();
            }
            NodeKind::Instance => {
                p.name = "Instance".into();
                p.clips_content = true;
            }
            NodeKind::Rectangle => {
                p.name = "Rectangle".into();
                p.fills = vec![Paint::solid(Color::from_hex_u32(0xD9D9D9))];
            }
            NodeKind::Ellipse => {
                p.name = "Ellipse".into();
                p.fills = vec![Paint::solid(Color::from_hex_u32(0xD9D9D9))];
            }
            NodeKind::BooleanOperation => {
                p.name = "Union".into();
                p.fills = vec![Paint::solid(Color::from_hex_u32(0xD9D9D9))];
            }
            NodeKind::Vector => {
                p.name = "Vector".into();
                p.strokes = vec![Paint::solid(Color::BLACK)];
                p.stroke_align = StrokeAlign::Center;
            }
            NodeKind::Text => {
                p.name = "Text".into();
                p.fills = vec![Paint::solid(Color::BLACK)];
                p.width = 0.0;
                p.height = 0.0;
            }
        }
        p
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
