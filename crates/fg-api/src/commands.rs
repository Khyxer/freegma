//! Command definitions. These types are the public contract of Freegma: the
//! UI, the live socket and the MCP server all speak them, and their JSON
//! schemas (with doc comments as descriptions) are what agents see.

use fg_model::{Color, NodeKind, PropsPatch};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// Reference to a node: an id like `"1:23"`, or `"$name"` for a node created
/// earlier in the same request with `"ref": "name"`.
pub type NodeRef = String;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TreeFormat {
    /// Compact indented outline, one node per line (token-efficient).
    #[default]
    Text,
    /// Nested JSON with every non-default property.
    Json,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetTreeParams {
    /// Node to start from. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<NodeRef>,
    /// Maximum depth below the root. Defaults to unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// Output format. Defaults to "text".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<TreeFormat>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetNodesParams {
    /// Nodes to read.
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindNodesParams {
    /// Case-insensitive substring of the layer name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Only nodes of this type.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<NodeKind>,
    /// Case-insensitive substring of a text node's content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Search inside this node. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<NodeRef>,
    /// Maximum number of results. Defaults to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateNodesParams {
    /// Parent for the new nodes. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeRef>,
    /// Position among the parent's children (0 = bottom). Defaults to the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Nodes to create, each optionally with nested children.
    pub nodes: Vec<NodeSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateNodesParams {
    /// Property changes, one entry per node.
    pub updates: Vec<UpdateSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteNodesParams {
    /// Nodes to delete (with all their children).
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveNodesParams {
    /// Nodes to move, kept in this order.
    pub ids: Vec<NodeRef>,
    /// New parent (page, frame or group). x/y stay relative to the parent unless keep_position.
    pub parent: NodeRef,
    /// Position among the new parent's other children (0 = bottom). Defaults to the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Keep the layers where they are on the page (adjusts x/y/rotation to the new parent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_position: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReorderKind {
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderNodesParams {
    /// Layers to restack among their siblings (each within its own parent).
    pub ids: Vec<NodeRef>,
    /// BRING_TO_FRONT / SEND_TO_BACK go to the top / bottom; BRING_FORWARD / SEND_BACKWARD move one step.
    pub order: ReorderKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AlignKind {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlignNodesParams {
    /// Layers to align. Several align to their combined bounds; a single layer aligns within its parent frame.
    pub ids: Vec<NodeRef>,
    pub align: AlignKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistributeNodesParams {
    /// Layers to space out (at least 2), in their current order along the axis.
    pub ids: Vec<NodeRef>,
    pub axis: Axis,
    /// Exact gap in pixels, starting from the first layer. Default: equal gaps between the first and last layers (needs 3+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DuplicateNodesParams {
    /// Nodes to duplicate (with their children). Copies go right above each original; a page is copied (as "<name> copy") after itself and shown.
    pub ids: Vec<NodeRef>,
    /// Horizontal offset of the copies, in pixels. Defaults to 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f64>,
    /// Vertical offset of the copies, in pixels. Defaults to 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GroupKind {
    #[default]
    Group,
    Frame,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupNodesParams {
    /// Sibling nodes to wrap (same parent).
    pub ids: Vec<NodeRef>,
    /// GROUP (default; resizes to fit its children) or FRAME (wrap in a frame).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<GroupKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BooleanOperationParams {
    /// Sibling shapes to combine (same parent), bottom to top as in the layer order.
    pub ids: Vec<NodeRef>,
    /// UNION (default), SUBTRACT (bottom minus the rest), INTERSECT or EXCLUDE.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<fg_model::BooleanOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlattenNodesParams {
    /// Shapes, vectors, boolean operations or groups to turn into VECTOR layers (ids are kept).
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UngroupNodesParams {
    /// Groups or frames to dissolve; their children move to the parent, keeping their position.
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateComponentParams {
    /// A frame to turn into a component, or several siblings to wrap in a new component.
    pub ids: Vec<NodeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateInstanceParams {
    /// The main component to instantiate.
    pub component: NodeRef,
    /// Parent for the instance. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeRef>,
    /// Position among the parent's children (0 = bottom). Defaults to the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// For a COMPONENT_SET (or a variant): the variant to use, e.g. {"size": "lg"}. Defaults to the first variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<std::collections::BTreeMap<String, String>>,
    /// Component property values for the new instance, e.g. {"Label": "Comprar"}.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<serde_json::Map<String, Value>>,
    /// Name to refer to the instance as "$ref" later in the same request.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CombineAsVariantsParams {
    /// Sibling components to put in a new COMPONENT_SET. Name them like "size=lg, state=hover" to define properties.
    pub ids: Vec<NodeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVariantParams {
    /// Instances of variant components.
    pub ids: Vec<NodeRef>,
    /// Property values to switch to, e.g. {"state": "hover"}. Unspecified properties keep their value.
    pub properties: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddComponentPropertyParams {
    /// Main component or component set (for variants).
    pub component: NodeRef,
    /// Property name shown on instances, e.g. "Label".
    pub name: String,
    /// TEXT (layer text), BOOLEAN (layer visibility) or INSTANCE_SWAP (nested instance's component).
    #[serde(rename = "type")]
    pub kind: fg_model::ComponentPropertyKind,
    /// Name of the layer inside the component that the property controls.
    pub layer: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveComponentPropertyParams {
    pub component: NodeRef,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetComponentPropertiesParams {
    /// Instances to change.
    pub ids: Vec<NodeRef>,
    /// Values by property name: text for TEXT, true/false for BOOLEAN, a component id for INSTANCE_SWAP.
    pub properties: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceIdsParams {
    /// Instances (or layers inside instances, for reset_overrides).
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePageParams {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCurrentPageParams {
    pub page: NodeRef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetSelectionParams {
    /// Nodes to select; empty clears the selection.
    pub ids: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchParams {
    /// Name of the change, shown in undo history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Commands run in order as one atomic, undoable transaction. `$refs`
    /// defined by earlier commands are visible to later ones.
    #[schemars(schema_with = "batch_commands_schema")]
    pub commands: Vec<Command>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenFileParams {
    /// The .fgm file to work on from now on (see the `files` tool). Omit to ask which file is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveParams {
    /// Where to write the .fgm file. Defaults to the file the document was opened from or last saved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderParams {
    /// Node or page to render. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<NodeRef>,
    /// Pixel density (1 = 100%). Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// The image is scaled down so its longest side fits. Defaults to 1600.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_dimension: Option<u32>,
    /// Background color; transparent if omitted (pages use their canvas color).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
}

/// Where image bytes come from: a file path or base64 data.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageSource {
    /// Path to a PNG, JPEG, WebP or GIF file, readable by the Freegma process (use absolute paths).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Base64-encoded image bytes (a "data:image/...;base64," prefix is accepted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddImageParams {
    #[serde(flatten)]
    pub source: ImageSource,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateImageParams {
    #[serde(flatten)]
    pub source: ImageSource,
    /// Parent for the new layer. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeRef>,
    /// Position among the parent's children (0 = bottom). Defaults to the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Defaults to the image's width (or keeps proportions if only height is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// Defaults to the image's height (or keeps proportions if only width is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Layer name. Defaults to the file name, or "Image".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// FILL (default), FIT, CROP or TILE.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_mode: Option<fg_model::ScaleMode>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportNodesParams {
    /// Layers or pages to export.
    pub ids: Vec<NodeRef>,
    /// PNG, JPG, SVG or PDF. Omit to use each layer's export_settings (PNG 1x if it has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<fg_model::ExportFormat>,
    /// PNG/JPG pixel density. Default 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Absolute path to write to: a file (single export) or a folder (files named like the layers).
    /// Without it, SVG comes back as text and other formats as base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetCssParams {
    /// Layer to inspect.
    pub id: NodeRef,
    /// Return Tailwind classes instead of CSS declarations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailwind: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSvgParams {
    /// SVG markup. Give this or `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    /// Absolute path of an .svg file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Parent for the new frame. Defaults to the current page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Frame name. Defaults to the file name, or "SVG".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTextStyleParams {
    /// TEXT layers to change.
    pub ids: Vec<NodeRef>,
    /// First character (index, inclusive). Omit start and end for the whole text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    /// End character (index, exclusive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// Properties to set: font_family, font_size, font_weight, italic, letter_spacing, text_decoration, text_case, fills.
    pub style: fg_model::TextStyle,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListFontsParams {
    /// Only families whose name contains this text (case-insensitive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ModeSpec {
    /// A mode name (an existing mode with this name is kept).
    Name(String),
    /// Rename a mode: {"mode_id": "1:5", "name": "Dark"}.
    Mode { mode_id: String, name: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVariableCollectionParams {
    /// Collection to change (id or name); omit to create one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// All the modes, in order, e.g. ["Light", "Dark"] (new collections default to ["Mode 1"]). Modes left out are removed; new modes copy the default mode's values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<ModeSpec>>,
    /// Mode used where no layer sets one (name or mode_id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariableSpec {
    /// Variable to change (id or name); omit to create one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Slashes group variables, e.g. "color/primary".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Required when creating.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<fg_model::VariableType>,
    /// Value per mode (mode name or mode_id; "*" = every mode): a color "#RRGGBB(AA)", number, string, boolean, or {"alias": "<variable id or name>"}. Modes without a value copy the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVariablesParams {
    /// Collection for new variables (id or name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    pub variables: Vec<VariableSpec>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStylesParams {
    /// Styles to create or change. Each: {"type": "PAINT"|"TEXT"|"EFFECT" (to create), "id": (id or name, to change), "name", "description", "from_node": (layer id to copy values from), then PAINT: "paints"; EFFECT: "effects"; TEXT: font_family, font_size, font_weight, italic, line_height, letter_spacing, paragraph_spacing, paragraph_indent, text_decoration, text_case}. Slashes in names group styles, e.g. "Brand/Primary".
    #[schemars(schema_with = "object_list_schema")]
    pub styles: Vec<Map<String, Value>>,
}

fn object_list_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({"type": "array", "items": {"type": "object"}})
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteAssetsParams {
    /// Styles, variables or collections (ids or names). Layers keep their current values; aliases to deleted variables become plain values.
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindVariableParams {
    /// Layers to change.
    pub ids: Vec<NodeRef>,
    /// Property to bind, e.g. "item_spacing", "corner_radius", "opacity", "visible", "characters", "font_size", or "fills.0" / "strokes.0" for a solid paint's color.
    pub field: String,
    /// Variable id or name; null unbinds (the current value stays).
    pub variable: Option<String>,
}

/// Compact schema for batch entries: repeating every command's full schema
/// would multiply the tool list size; agents already know each tool's params.
fn batch_commands_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "array",
        "description": "Each entry is {\"command\": \"<tool name>\", ...that tool's parameters}, e.g. {\"command\": \"update_nodes\", \"updates\": [...]}.",
        "items": {
            "type": "object",
            "properties": {"command": {"type": "string", "enum": [
                "create_nodes", "update_nodes", "delete_nodes", "move_nodes", "reorder_nodes", "align_nodes", "distribute_nodes", "duplicate_nodes",
                "group_nodes", "ungroup_nodes", "boolean_operation", "flatten_nodes", "create_component", "create_instance", "detach_instance",
                "reset_overrides", "combine_as_variants", "set_variant", "add_component_property",
                "remove_component_property", "set_component_properties", "create_page",
                "set_current_page", "set_selection", "add_image", "create_image", "import_svg", "export_nodes", "get_css", "get_tree", "get_nodes", "find_nodes", "get_document", "get_selection", "list_fonts", "set_text_style",
                "list_variables", "list_styles", "set_variable_collection", "set_variables", "set_styles", "delete_assets", "bind_variable"
            ]}},
            "required": ["command"]
        }
    })
}

/// Every operation of the API. Serialized as `{"command": "<name>", ...params}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    GetDocument(Empty),
    GetTree(GetTreeParams),
    GetNodes(GetNodesParams),
    FindNodes(FindNodesParams),
    CreateNodes(CreateNodesParams),
    UpdateNodes(UpdateNodesParams),
    DeleteNodes(DeleteNodesParams),
    MoveNodes(MoveNodesParams),
    ReorderNodes(ReorderNodesParams),
    AlignNodes(AlignNodesParams),
    DistributeNodes(DistributeNodesParams),
    DuplicateNodes(DuplicateNodesParams),
    GroupNodes(GroupNodesParams),
    UngroupNodes(UngroupNodesParams),
    BooleanOperation(BooleanOperationParams),
    FlattenNodes(FlattenNodesParams),
    CreateComponent(CreateComponentParams),
    CreateInstance(CreateInstanceParams),
    DetachInstance(InstanceIdsParams),
    ResetOverrides(InstanceIdsParams),
    CombineAsVariants(CombineAsVariantsParams),
    SetVariant(SetVariantParams),
    AddComponentProperty(AddComponentPropertyParams),
    RemoveComponentProperty(RemoveComponentPropertyParams),
    SetComponentProperties(SetComponentPropertiesParams),
    CreatePage(CreatePageParams),
    AddImage(AddImageParams),
    CreateImage(CreateImageParams),
    ImportSvg(ImportSvgParams),
    ExportNodes(ExportNodesParams),
    GetCss(GetCssParams),
    SetCurrentPage(SetCurrentPageParams),
    GetSelection(Empty),
    ListFonts(ListFontsParams),
    SetTextStyle(SetTextStyleParams),
    ListVariables(Empty),
    ListStyles(Empty),
    SetVariableCollection(SetVariableCollectionParams),
    SetVariables(SetVariablesParams),
    SetStyles(SetStylesParams),
    DeleteAssets(DeleteAssetsParams),
    BindVariable(BindVariableParams),
    SetSelection(SetSelectionParams),
    Batch(BatchParams),
    Undo(Empty),
    Redo(Empty),
    Render(RenderParams),
    Save(SaveParams),
    OpenFile(OpenFileParams),
}

impl Command {
    /// Whether the command changes the document (and so creates an undo step).
    pub fn is_mutation(&self) -> bool {
        matches!(
            self,
            Command::CreateNodes(_)
                | Command::UpdateNodes(_)
                | Command::DeleteNodes(_)
                | Command::MoveNodes(_)
                | Command::ReorderNodes(_)
                | Command::AlignNodes(_)
                | Command::DistributeNodes(_)
                | Command::DuplicateNodes(_)
                | Command::GroupNodes(_)
                | Command::UngroupNodes(_)
                | Command::BooleanOperation(_)
                | Command::FlattenNodes(_)
                | Command::CreateComponent(_)
                | Command::CreateInstance(_)
                | Command::DetachInstance(_)
                | Command::ResetOverrides(_)
                | Command::CombineAsVariants(_)
                | Command::SetVariant(_)
                | Command::AddComponentProperty(_)
                | Command::RemoveComponentProperty(_)
                | Command::SetComponentProperties(_)
                | Command::CreatePage(_)
                | Command::CreateImage(_)
                | Command::ImportSvg(_)
                | Command::SetTextStyle(_)
                | Command::SetVariableCollection(_)
                | Command::SetVariables(_)
                | Command::SetStyles(_)
                | Command::DeleteAssets(_)
                | Command::BindVariable(_)
                | Command::Batch(_)
        )
    }

    pub fn name(&self) -> &'static str {
        match self {
            Command::GetDocument(_) => "get_document",
            Command::GetTree(_) => "get_tree",
            Command::GetNodes(_) => "get_nodes",
            Command::FindNodes(_) => "find_nodes",
            Command::CreateNodes(_) => "create_nodes",
            Command::UpdateNodes(_) => "update_nodes",
            Command::DeleteNodes(_) => "delete_nodes",
            Command::MoveNodes(_) => "move_nodes",
            Command::ReorderNodes(_) => "reorder_nodes",
            Command::AlignNodes(_) => "align_nodes",
            Command::DistributeNodes(_) => "distribute_nodes",
            Command::DuplicateNodes(_) => "duplicate_nodes",
            Command::GroupNodes(_) => "group_nodes",
            Command::UngroupNodes(_) => "ungroup_nodes",
            Command::BooleanOperation(_) => "boolean_operation",
            Command::FlattenNodes(_) => "flatten_nodes",
            Command::CreateComponent(_) => "create_component",
            Command::CreateInstance(_) => "create_instance",
            Command::DetachInstance(_) => "detach_instance",
            Command::ResetOverrides(_) => "reset_overrides",
            Command::CombineAsVariants(_) => "combine_as_variants",
            Command::SetVariant(_) => "set_variant",
            Command::AddComponentProperty(_) => "add_component_property",
            Command::RemoveComponentProperty(_) => "remove_component_property",
            Command::SetComponentProperties(_) => "set_component_properties",
            Command::CreatePage(_) => "create_page",
            Command::AddImage(_) => "add_image",
            Command::CreateImage(_) => "create_image",
            Command::ImportSvg(_) => "import_svg",
            Command::ExportNodes(_) => "export_nodes",
            Command::GetCss(_) => "get_css",
            Command::SetCurrentPage(_) => "set_current_page",
            Command::GetSelection(_) => "get_selection",
            Command::ListFonts(_) => "list_fonts",
            Command::SetTextStyle(_) => "set_text_style",
            Command::ListVariables(_) => "list_variables",
            Command::ListStyles(_) => "list_styles",
            Command::SetVariableCollection(_) => "set_variable_collection",
            Command::SetVariables(_) => "set_variables",
            Command::SetStyles(_) => "set_styles",
            Command::DeleteAssets(_) => "delete_assets",
            Command::BindVariable(_) => "bind_variable",
            Command::SetSelection(_) => "set_selection",
            Command::Batch(_) => "batch",
            Command::Undo(_) => "undo",
            Command::Redo(_) => "redo",
            Command::Render(_) => "render",
            Command::Save(_) => "save",
            Command::OpenFile(_) => "open_file",
        }
    }
}

// ---- Flat specs: {"type": ..., "children": [...], ...props} -----------------

/// A node to create: `type`, any node properties, optional `ref` and nested
/// `children`. Example:
/// `{"type":"FRAME","name":"Card","width":320,"height":200,"fills":["#FFFFFF"],
///   "children":[{"type":"TEXT","characters":"Hello","x":16,"y":16}]}`
#[derive(Clone, Debug, PartialEq)]
pub struct NodeSpec {
    pub kind: NodeKind,
    pub reference: Option<String>,
    pub props: PropsPatch,
    pub children: Vec<NodeSpec>,
}

/// Property changes for one node: `id` plus the properties to set.
/// Example: `{"id":"1:23","x":40,"fills":["#0D99FF"]}`
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateSpec {
    pub id: NodeRef,
    pub props: PropsPatch,
}

fn take<T: serde::de::DeserializeOwned, E: serde::de::Error>(map: &mut Map<String, Value>, key: &str) -> Result<Option<T>, E> {
    map.remove(key)
        .map(|v| serde_json::from_value(v).map_err(|e| E::custom(format!("{key}: {e}"))))
        .transpose()
}

fn props_from<E: serde::de::Error>(map: Map<String, Value>) -> Result<PropsPatch, E> {
    serde_json::from_value(Value::Object(map)).map_err(E::custom)
}

fn props_into_map(props: &PropsPatch) -> Map<String, Value> {
    match serde_json::to_value(props).expect("serializable") {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

impl<'de> Deserialize<'de> for NodeSpec {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut map = Map::deserialize(d)?;
        let kind = take(&mut map, "type")?.ok_or_else(|| serde::de::Error::custom("node spec needs a \"type\""))?;
        let reference: Option<String> = take(&mut map, "ref")?;
        let children = take(&mut map, "children")?.unwrap_or_default();
        Ok(Self { kind, reference, props: props_from(map)?, children })
    }
}

impl Serialize for NodeSpec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = props_into_map(&self.props);
        map.insert("type".into(), serde_json::to_value(self.kind).expect("serializable"));
        if let Some(r) = &self.reference {
            map.insert("ref".into(), r.clone().into());
        }
        if !self.children.is_empty() {
            map.insert("children".into(), serde_json::to_value(&self.children).expect("serializable"));
        }
        map.serialize(s)
    }
}

impl JsonSchema for NodeSpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "NodeSpec".into()
    }

    fn json_schema(g: &mut SchemaGenerator) -> Schema {
        let mut schema = PropsPatch::json_schema(g);
        let kind = g.subschema_for::<NodeKind>();
        let children = g.subschema_for::<Vec<NodeSpec>>();
        let obj = schema.ensure_object();
        obj.insert(
            "description".into(),
            "A node to create: `type`, any node properties, optional `ref` and nested `children`.".into(),
        );
        let props = obj.entry("properties").or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(props) = props {
            props.insert("type".into(), kind.into());
            props.insert(
                "ref".into(),
                json_schema!({"type": "string", "description": "Name for this node, usable as \"$name\" by later nodes/commands in the same request."}).into(),
            );
            let mut children: Value = children.into();
            if let Value::Object(c) = &mut children {
                c.insert("description".into(), "Child nodes (frames and groups only).".into());
            }
            props.insert("children".into(), children);
            // Managed by Freegma (instances, component properties): not for agents to set.
            for internal in ["component_source", "overridden", "component_properties"] {
                props.remove(internal);
            }
        }
        obj.insert("required".into(), Value::Array(vec!["type".into()]));
        schema
    }
}

impl<'de> Deserialize<'de> for UpdateSpec {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut map = Map::deserialize(d)?;
        let id = take(&mut map, "id")?.ok_or_else(|| serde::de::Error::custom("update needs an \"id\""))?;
        Ok(Self { id, props: props_from(map)? })
    }
}

impl Serialize for UpdateSpec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = props_into_map(&self.props);
        map.insert("id".into(), self.id.clone().into());
        map.serialize(s)
    }
}

impl JsonSchema for UpdateSpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UpdateSpec".into()
    }

    // Not the full property list: it's identical to create_nodes' node properties, and
    // repeating it would double the tool list agents load (they're validated all the same).
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "description": "Node id plus the properties to change, with the same names and types as create_nodes' node properties (e.g. x, width, fills, effects, characters, layout_mode). Unknown properties are rejected.",
            "properties": {"id": {"type": "string", "description": "Node id (\"1:23\") or \"$ref\"."}},
            "required": ["id"],
            "additionalProperties": true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_roundtrip() {
        let json = serde_json::json!({
            "command": "batch",
            "label": "Card",
            "commands": [
                {"command": "create_nodes", "nodes": [{"type": "FRAME", "ref": "card", "width": 320, "fills": ["#FFFFFF"],
                    "children": [{"type": "TEXT", "characters": "Hi"}]}]},
                {"command": "update_nodes", "updates": [{"id": "$card", "x": 10}]}
            ]
        });
        let cmd: Command = serde_json::from_value(json.clone()).unwrap();
        let back = serde_json::to_value(&cmd).unwrap();
        let again: Command = serde_json::from_value(back).unwrap();
        assert_eq!(cmd, again);
    }

    #[test]
    fn typo_in_spec_is_an_error() {
        let r: Result<NodeSpec, _> = serde_json::from_value(serde_json::json!({"type": "FRAME", "widht": 3}));
        let msg = r.unwrap_err().to_string();
        assert!(msg.contains("widht"), "{msg}");
    }

    #[test]
    fn schema_has_flat_props() {
        let s = serde_json::to_value(schemars::schema_for!(CreateNodesParams)).unwrap();
        let spec = &s["$defs"]["NodeSpec"]["properties"];
        assert!(spec["type"].is_object() && spec["width"].is_object() && spec["children"].is_object(), "{s:#}");
    }
}
