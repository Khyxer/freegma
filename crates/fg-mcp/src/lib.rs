//! MCP server for Freegma. Every tool maps to one command of `fg-api`, run
//! against one of two backends:
//! - **live**: a running Freegma app (changes appear on the user's canvas);
//! - **headless**: a document file on disk (no app or GPU needed).

use base64::Engine as _;
use fg_api::commands::*;
use fg_api::{Command, Engine, Response};
use fg_model::Document;
use rmcp::handler::server::{tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, Peer, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub mod files;

/// Where commands are executed.
pub trait Backend: Send + Sync + 'static {
    fn execute(&self, cmd: Command, author: &str) -> Result<Response, String>;
    fn describe(&self) -> String;
}

/// Operates on a document file; saves after every change. `open_file`
/// switches to another file.
pub struct Headless {
    state: Mutex<(Engine, PathBuf)>,
}

/// Loads `path`, or an empty document if it doesn't exist.
fn load(path: &Path) -> anyhow::Result<Document> {
    // Single-writer for now: every session uses client 1, continuing the
    // file's id sequence. Multiplayer will hand out distinct client ids.
    let client = 1;
    Ok(if path.exists() { Document::from_bytes(&std::fs::read(path)?, client)? } else { Document::new(client) })
}

fn write(engine: &Engine, path: &Path) -> std::io::Result<()> {
    let tmp = path.with_extension("fgm.tmp");
    std::fs::write(&tmp, engine.document().to_bytes())?;
    std::fs::rename(tmp, path)
}

impl Headless {
    /// Opens `path`, or creates an empty document there if it doesn't exist.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let engine = Engine::new(load(path)?);
        if !path.exists() {
            write(&engine, path)?;
        }
        Ok(Self { state: Mutex::new((engine, path.to_path_buf())) })
    }
}

impl Backend for Headless {
    fn execute(&self, cmd: Command, author: &str) -> Result<Response, String> {
        let mut state = self.state.lock().map_err(|_| "engine poisoned".to_string())?;
        let (engine, path) = &mut *state;
        match &cmd {
            // Every change is already on disk; `save` just writes to another path if asked.
            Command::Save(p) => {
                let to = p.path.as_deref().map_or(path.clone(), PathBuf::from);
                fg_api::save_document(engine.document(), &to).map_err(|e| format!("couldn't save {}: {e}", to.display()))?;
                return Ok(Response::Json(serde_json::json!({"saved": to.display().to_string()})));
            }
            Command::OpenFile(p) => {
                let Some(to) = p.path.as_deref().map(PathBuf::from) else {
                    return Ok(Response::Json(serde_json::json!({"path": path.display().to_string()})));
                };
                if !to.is_file() {
                    return Err(format!("{} doesn't exist (create it with the files tool)", to.display()));
                }
                let doc = load(&to).map_err(|e| format!("couldn't open {}: {e}", to.display()))?;
                *engine = Engine::new(doc);
                *path = to.clone();
                if let Ok(mut lib) = fg_library::Library::open_default() {
                    lib.record_open(&to).ok();
                }
                return Ok(Response::Json(serde_json::json!({"opened": to.display().to_string()})));
            }
            _ => {}
        }
        let before = engine.document().version();
        let r = engine.execute(cmd, author).map_err(|e| e.to_string())?;
        if engine.document().version() != before {
            write(engine, path).map_err(|e| format!("changes applied but saving failed: {e}"))?;
        }
        Ok(r)
    }

    fn describe(&self) -> String {
        let path = self.state.lock().map(|s| s.1.display().to_string()).unwrap_or_default();
        format!("headless, editing file {path}")
    }
}

/// Forwards commands to a running Freegma app over its local socket.
#[cfg(unix)]
pub struct Live {
    client: Mutex<Option<fg_api::live::LiveClient>>,
}

#[cfg(unix)]
impl Live {
    pub fn new() -> Self {
        Self { client: Mutex::new(fg_api::live::LiveClient::connect().ok()) }
    }
}

#[cfg(unix)]
impl Default for Live {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
impl Backend for Live {
    fn execute(&self, cmd: Command, author: &str) -> Result<Response, String> {
        let mut slot = self.client.lock().map_err(|_| "connection poisoned".to_string())?;
        // Reconnect once if the app was restarted.
        for attempt in 0..2 {
            if slot.is_none() {
                *slot = fg_api::live::LiveClient::connect().ok();
            }
            let Some(client) = slot.as_mut() else { break };
            match client.execute(cmd.clone(), author) {
                Ok(r) => return r,
                Err(_) if attempt == 0 => *slot = None,
                Err(e) => return Err(format!("lost connection to Freegma: {e}")),
            }
        }
        Err(format!(
            "Freegma is not running (no socket at {}). Ask the user to open the Freegma app, \
             or use a headless server (`fg mcp --file design.fgm`).",
            fg_api::live::socket_path().display()
        ))
    }

    fn describe(&self) -> String {
        "live, connected to the running Freegma app".into()
    }
}

#[derive(Clone)]
pub struct FreegmaServer {
    backend: Arc<dyn Backend>,
    /// Routes with compacted schemas (served by `tool_handler`).
    tool_router: ToolRouter<Self>,
}

fn author(peer: &Peer<RoleServer>) -> String {
    let name = peer.peer_info().map(|i| i.client_info.name.clone()).unwrap_or_default();
    if name.is_empty() { "agent".into() } else { format!("agent:{name}") }
}

impl FreegmaServer {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        let mut tool_router = Self::tool_router();
        for route in tool_router.map.values_mut() {
            let mut schema = serde_json::Value::Object((*route.attr.input_schema).clone());
            compact_schema(&mut schema);
            if let serde_json::Value::Object(o) = schema {
                route.attr.input_schema = std::sync::Arc::new(o);
            }
        }
        Self { backend, tool_router }
    }

    async fn call(&self, cmd: Command, peer: &Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        let backend = self.backend.clone();
        let author = author(peer);
        let r = tokio::task::spawn_blocking(move || backend.execute(cmd, &author))
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(match r {
            Ok(Response::Json(serde_json::Value::String(s))) => CallToolResult::success(vec![ContentBlock::text(s)]),
            Ok(Response::Json(v)) => CallToolResult::success(vec![ContentBlock::text(v.to_string())]),
            Ok(Response::Image { png, width, height }) => CallToolResult::success(vec![
                ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(png), "image/png"),
                ContentBlock::text(format!("{width}x{height} px")),
            ]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e)]),
        })
    }
}

/// Drops schema keywords that cost tokens without helping agents: number
/// formats ("double", "uint32"…), titles and the meta-schema URI. Keys of
/// `properties` maps are parameter names, so those are never removed.
fn compact_schema(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(o) => {
            o.remove("$schema");
            if o.get("title").is_some_and(|t| t.is_string()) {
                o.remove("title");
            }
            if o.get("format").and_then(|f| f.as_str()).is_some_and(|f| !matches!(f, "uri" | "date-time")) {
                o.remove("format");
            }
            for (k, child) in o.iter_mut() {
                match (k.as_str(), child) {
                    ("properties" | "$defs" | "definitions", serde_json::Value::Object(map)) => map.values_mut().for_each(compact_schema),
                    (_, child) => compact_schema(child),
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(compact_schema),
        _ => {}
    }
}

#[tool_router]
impl FreegmaServer {
    #[tool(description = "Pages, current page, selection and document stats. Call this first.")]
    async fn get_document(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GetDocument(Empty {}), &peer).await
    }

    #[tool(description = "Layer tree of a page or node. The default text format is a compact outline: \
        `TYPE id \"name\" x,y WxH key=value...` with only non-default properties, top-most layer first.")]
    async fn get_tree(&self, p: Parameters<GetTreeParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GetTree(p.0), &peer).await
    }

    #[tool(description = "Every property of the given nodes, plus children ids and absolute bounds.")]
    async fn get_nodes(&self, p: Parameters<GetNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GetNodes(p.0), &peer).await
    }

    #[tool(description = "Search layers by name, type or text content.")]
    async fn find_nodes(&self, p: Parameters<FindNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::FindNodes(p.0), &peer).await
    }

    #[tool(description = "Create layers. Pass whole structures at once with nested `children` \
        (FRAME/GROUP only); give nodes a `ref` to target them as \"$ref\" later in the same request. \
        Returns the created ids.")]
    async fn create_nodes(&self, p: Parameters<CreateNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CreateNodes(p.0), &peer).await
    }

    #[tool(description = "Change properties of existing layers: [{\"id\": \"1:2\", \"x\": 10, \"fills\": [\"#FF0000\"]}].")]
    async fn update_nodes(&self, p: Parameters<UpdateNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::UpdateNodes(p.0), &peer).await
    }

    #[tool(description = "Delete layers and everything inside them.")]
    async fn delete_nodes(&self, p: Parameters<DeleteNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::DeleteNodes(p.0), &peer).await
    }

    #[tool(description = "Move layers into another parent and/or reorder them. x/y stay relative to the new parent.")]
    async fn move_nodes(&self, p: Parameters<MoveNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::MoveNodes(p.0), &peer).await
    }

    #[tool(description = "Restack layers among their siblings: BRING_TO_FRONT, BRING_FORWARD, SEND_BACKWARD, SEND_TO_BACK.")]
    async fn reorder_nodes(&self, p: Parameters<ReorderNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ReorderNodes(p.0), &peer).await
    }

    #[tool(description = "Align layers' edges or centers (to their combined bounds, or a single layer within its parent frame). Skips locked and auto layout children.")]
    async fn align_nodes(&self, p: Parameters<AlignNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::AlignNodes(p.0), &peer).await
    }

    #[tool(description = "Space layers evenly along an axis (equal gaps between the outermost ones, or an exact spacing).")]
    async fn distribute_nodes(&self, p: Parameters<DistributeNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::DistributeNodes(p.0), &peer).await
    }

    #[tool(description = "Duplicate layers (with children). Copies go right above each original, moved by offset_x/offset_y.")]
    async fn duplicate_nodes(&self, p: Parameters<DuplicateNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::DuplicateNodes(p.0), &peer).await
    }

    #[tool(description = "Wrap sibling layers in a GROUP (hugs its children) or a FRAME. Positions on screen don't change.")]
    async fn group_nodes(&self, p: Parameters<GroupNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GroupNodes(p.0), &peer).await
    }

    #[tool(description = "Dissolve groups or frames, moving their children to the parent without moving them on screen.")]
    async fn ungroup_nodes(&self, p: Parameters<UngroupNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::UngroupNodes(p.0), &peer).await
    }

    #[tool(description = "Combine sibling shapes into a BOOLEAN_OPERATION (UNION, SUBTRACT = bottom minus the rest, \
        INTERSECT, EXCLUDE). It's painted with its own fills/strokes (taken from the bottom layer); children stay editable.")]
    async fn boolean_operation(&self, p: Parameters<BooleanOperationParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::BooleanOperation(p.0), &peer).await
    }

    #[tool(description = "Turn shapes, boolean operations or groups into plain VECTOR layers with the same outline (ids are kept).")]
    async fn flatten_nodes(&self, p: Parameters<FlattenNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::FlattenNodes(p.0), &peer).await
    }

    #[tool(description = "Turn a frame into a main component (or wrap several layers in a new one). Instances mirror it.")]
    async fn create_component(&self, p: Parameters<CreateComponentParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CreateComponent(p.0), &peer).await
    }

    #[tool(description = "Place an instance of a main component. Instances stay in sync with the component; \
        properties you change inside an instance become overrides that updates won't overwrite.")]
    async fn create_instance(&self, p: Parameters<CreateInstanceParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CreateInstance(p.0), &peer).await
    }

    #[tool(description = "Turn instances into ordinary frames, no longer linked to their component.")]
    async fn detach_instance(&self, p: Parameters<InstanceIdsParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::DetachInstance(p.0), &peer).await
    }

    #[tool(description = "Drop local overrides on instances (or layers inside them) so they match the main component again.")]
    async fn reset_overrides(&self, p: Parameters<InstanceIdsParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ResetOverrides(p.0), &peer).await
    }

    #[tool(description = "Put sibling components into a COMPONENT_SET as variants. Variant properties come from \
        component names like \"size=lg, state=hover\".")]
    async fn combine_as_variants(&self, p: Parameters<CombineAsVariantsParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CombineAsVariants(p.0), &peer).await
    }

    #[tool(description = "Switch instances to another variant by property values, e.g. {\"state\": \"hover\"}. \
        Overrides on layers with the same name are kept.")]
    async fn set_variant(&self, p: Parameters<SetVariantParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetVariant(p.0), &peer).await
    }

    #[tool(description = "Expose a component property bound to a layer by name: TEXT (its text), BOOLEAN (its visibility) \
        or INSTANCE_SWAP (a nested instance's component). Put them on the COMPONENT_SET for variants.")]
    async fn add_component_property(&self, p: Parameters<AddComponentPropertyParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::AddComponentProperty(p.0), &peer).await
    }

    #[tool(description = "Import SVG markup or an .svg file as a FRAME with groups, vectors (fills, strokes, gradients) and images.")]
    async fn import_svg(&self, p: Parameters<ImportSvgParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ImportSvg(p.0), &peer).await
    }

    #[tool(description = "Export layers or pages as PNG, JPG, SVG or PDF (text becomes outlines). \
        Without `format`, uses each layer's export_settings.")]
    async fn export_nodes(&self, p: Parameters<ExportNodesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ExportNodes(p.0), &peer).await
    }

    #[tool(description = "CSS (or Tailwind classes) for a layer, like a design handoff inspect panel.")]
    async fn get_css(&self, p: Parameters<GetCssParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GetCss(p.0), &peer).await
    }

    #[tool(description = "Place an image (PNG, JPEG, WebP, GIF) as a new rectangle with an image fill, at its natural size \
        unless width/height are given. Takes an absolute file path or base64 data.")]
    async fn create_image(&self, p: Parameters<CreateImageParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CreateImage(p.0), &peer).await
    }

    #[tool(description = "Add an image to the document without placing it; returns its image_hash for IMAGE paints \
        ({\"type\":\"IMAGE\",\"image_hash\":\"...\",\"scale_mode\":\"FILL\"}).")]
    async fn add_image(&self, p: Parameters<AddImageParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::AddImage(p.0), &peer).await
    }

    #[tool(description = "Remove a component property definition.")]
    async fn remove_component_property(&self, p: Parameters<RemoveComponentPropertyParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::RemoveComponentProperty(p.0), &peer).await
    }

    #[tool(description = "Set component property values on instances, e.g. {\"Label\": \"Comprar\", \"Show icon\": false, \"Icon\": \"1:9\"}.")]
    async fn set_component_properties(&self, p: Parameters<SetComponentPropertiesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetComponentProperties(p.0), &peer).await
    }

    #[tool(description = "Add a page and make it the current page.")]
    async fn create_page(&self, p: Parameters<CreatePageParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::CreatePage(p.0), &peer).await
    }

    #[tool(description = "Switch the current page.")]
    async fn set_current_page(&self, p: Parameters<SetCurrentPageParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetCurrentPage(p.0), &peer).await
    }

    #[tool(description = "Layers currently selected in the editor, with all their properties. \
        When the user says \"this\" or \"the selected ...\", this is what they mean.")]
    async fn get_selection(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::GetSelection(Empty {}), &peer).await
    }

    #[tool(description = "Style part of a text (mixed styles, like Figma's setRange*): characters start..end \
        (character indices, end exclusive) of TEXT layers get the given font_family, font_size, font_weight, italic, \
        letter_spacing, text_decoration, text_case or fills. Omit start/end to style the whole text. \
        Ranges are listed as text_style_ranges and follow later edits of characters.")]
    async fn set_text_style(&self, p: Parameters<SetTextStyleParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetTextStyle(p.0), &peer).await
    }

    #[tool(description = "Font families available for text (bundled Inter plus the fonts installed on this machine), \
        with their usable weights and whether an italic exists. Use a family exactly as listed in font_family; \
        text in a family that isn't installed is drawn with a fallback and marked missing_font.")]
    async fn list_fonts(&self, p: Parameters<ListFontsParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ListFonts(p.0), &peer).await
    }

    #[tool(description = "Variable collections of the document, with their modes and variables (id, name, type, value per mode).")]
    async fn list_variables(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ListVariables(Empty {}), &peer).await
    }

    #[tool(description = "Paint, text and effect styles of the document, with their values.")]
    async fn list_styles(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::ListStyles(Empty {}), &peer).await
    }

    #[tool(description = "Create a variable collection (omit id) or change one: name, modes (e.g. Light/Dark), default mode.")]
    async fn set_variable_collection(&self, p: Parameters<SetVariableCollectionParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetVariableCollection(p.0), &peer).await
    }

    #[tool(description = "Create variables (omit id) or change them (id or name): name, values per mode, description. \
        Layers bound to them update.")]
    async fn set_variables(&self, p: Parameters<SetVariablesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetVariables(p.0), &peer).await
    }

    #[tool(description = "Create styles (with type, omit id) or change them (id or name). Layers using them update.")]
    async fn set_styles(&self, p: Parameters<SetStylesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetStyles(p.0), &peer).await
    }

    #[tool(description = "Delete styles, variables or variable collections.")]
    async fn delete_assets(&self, p: Parameters<DeleteAssetsParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::DeleteAssets(p.0), &peer).await
    }

    #[tool(description = "Bind a layer property to a variable (or unbind with null). The property then follows the variable \
        in the mode of the layer's frame (explicit_variable_modes).")]
    async fn bind_variable(&self, p: Parameters<BindVariableParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::BindVariable(p.0), &peer).await
    }

    #[tool(description = "Select layers in the editor (e.g. to show the user what you changed).")]
    async fn set_selection(&self, p: Parameters<SetSelectionParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::SetSelection(p.0), &peer).await
    }

    #[tool(description = "Run several commands as one atomic, undoable step. Each entry is \
        {\"command\": \"<tool name>\", ...its parameters}. `$refs` carry across commands.")]
    async fn batch(&self, p: Parameters<BatchParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::Batch(p.0), &peer).await
    }

    #[tool(description = "Undo your last change. Only affects changes made by you, never the user's.")]
    async fn undo(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::Undo(Empty {}), &peer).await
    }

    #[tool(description = "Redo your last undone change.")]
    async fn redo(&self, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::Redo(Empty {}), &peer).await
    }

    #[tool(description = "Save the document to its .fgm file (or to `path`).")]
    async fn save(&self, p: Parameters<SaveParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::Save(p.0), &peer).await
    }

    #[tool(description = "The user's files (local library): list recents/drafts/a project/all/starred/projects/trash \
        or search; open one to work on (live: opens a tab in the app); create, create_project, rename, duplicate, \
        move, trash, restore, star.")]
    async fn files(&self, p: Parameters<files::FilesParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        let p = p.0;
        if p.action == Some(files::FilesAction::Open) {
            return self.call(Command::OpenFile(OpenFileParams { path: p.path }), &peer).await;
        }
        let r = tokio::task::spawn_blocking(move || files::run(&p)).await.map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(match r {
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(v.to_string())]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
        })
    }

    #[tool(description = "Render a node or page to a PNG image so you can see the result.")]
    async fn render(&self, p: Parameters<RenderParams>, peer: Peer<RoleServer>) -> Result<CallToolResult, ErrorData> {
        self.call(Command::Render(p.0), &peer).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for FreegmaServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("freegma", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!("{}\nThis server is {}.", fg_api::AGENT_GUIDE, self.backend.describe()))
    }
}

/// Serves MCP over stdio until the client disconnects.
pub async fn serve_stdio(backend: Arc<dyn Backend>) -> anyhow::Result<()> {
    let service = FreegmaServer::new(backend).serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
