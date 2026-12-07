use crate::commands::*;
use crate::tree;
use crate::{ApiError, Response};
use fg_model::{Document, NodeId, NodeKind, Op, PropsPatch, TextAutoResize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

/// One undoable step.
#[derive(Clone, Debug)]
struct Transaction {
    label: String,
    /// Ops that revert the transaction.
    revert: Vec<Op>,
    /// Consecutive transactions with the same key merge into one undo step
    /// (e.g. every mouse move of a drag).
    merge_key: Option<String>,
}

/// A committed change, for showing who did what (e.g. highlighting the
/// layers an agent just touched).
#[derive(Clone, Debug)]
pub struct Activity {
    pub seq: u64,
    pub author: String,
    pub label: String,
    pub nodes: Vec<NodeId>,
}

/// The editing core: a document plus session state (current page,
/// selection, per-author undo history). Everything — UI, live socket, MCP —
/// changes the document through [`Engine::execute`].
pub struct Engine {
    doc: Document,
    current_page: NodeId,
    selection: Vec<NodeId>,
    undo: HashMap<String, Vec<Transaction>>,
    redo: HashMap<String, Vec<Transaction>>,
    activity: VecDeque<Activity>,
    activity_seq: u64,
}

/// Mutable context of one transaction.
pub(crate) struct Tx<'a> {
    pub(crate) doc: &'a mut Document,
    current_page: &'a mut NodeId,
    selection: &'a mut Vec<NodeId>,
    /// Inverse ops per applied op, in application order (reverted backwards).
    pub(crate) revert: Vec<Vec<Op>>,
    refs: HashMap<String, NodeId>,
    pub(crate) touched: Vec<NodeId>,
    /// Vectors whose paths were set in this transaction (their box follows the paths).
    paths_set: std::collections::HashSet<NodeId>,
    /// A style or variable changed: every layer's bindings are re-resolved.
    pub(crate) assets_changed: bool,
}

impl Tx<'_> {
    pub(crate) fn apply(&mut self, op: Op) -> Result<(), ApiError> {
        if let Op::SetAsset { .. } = &op {
            self.assets_changed = true;
            let inverse = self.doc.apply(&op)?;
            self.revert.push(inverse);
            return Ok(());
        }
        // Removed/moved nodes leave their old parent: it changed too (e.g. a group to refit).
        if let Op::Remove { id } | Op::Move { id, .. } = &op
            && let Some(parent) = self.doc.get(*id).and_then(|n| n.parent)
        {
            self.touched.push(parent);
        }
        match &op {
            Op::Insert { id, kind: NodeKind::Vector, .. } => {
                self.paths_set.insert(*id);
            }
            Op::Set { id, patch } if patch.vector_paths.is_some() => {
                self.paths_set.insert(*id);
            }
            _ => {}
        }
        let inverse = self.doc.apply(&op)?;
        self.touched.push(op.target());
        self.revert.push(inverse);
        Ok(())
    }

    pub(crate) fn resolve(&self, r: &str) -> Result<NodeId, ApiError> {
        let id = if let Some(name) = r.strip_prefix('$') {
            *self.refs.get(name).ok_or_else(|| ApiError::UnknownRef(name.to_string()))?
        } else {
            r.parse().map_err(ApiError::Invalid)?
        };
        self.doc.node(id)?;
        Ok(id)
    }
}

impl Engine {
    pub fn new(doc: Document) -> Self {
        let current_page = doc.pages()[0];
        Self {
            doc,
            current_page,
            selection: vec![],
            undo: HashMap::new(),
            redo: HashMap::new(),
            activity: VecDeque::new(),
            activity_seq: 0,
        }
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn current_page(&self) -> NodeId {
        self.current_page
    }

    pub fn selection(&self) -> &[NodeId] {
        &self.selection
    }

    /// Recent committed changes, oldest first.
    pub fn activity(&self) -> impl DoubleEndedIterator<Item = &Activity> {
        self.activity.iter()
    }

    /// Selection changes from the UI don't go through the undo history.
    pub fn select(&mut self, ids: Vec<NodeId>) {
        self.selection = ids.into_iter().filter(|id| self.doc.get(*id).is_some()).collect();
    }

    pub fn set_page(&mut self, page: NodeId) {
        if self.doc.get(page).is_some_and(|n| n.kind == NodeKind::Page) {
            self.current_page = page;
            self.selection.clear();
        }
    }

    /// Runs a command on behalf of `author` ("user", "agent:claude", ...).
    pub fn execute(&mut self, cmd: Command, author: &str) -> Result<Response, ApiError> {
        self.execute_merged(cmd, author, None)
    }

    /// Like [`Engine::execute`], but merges into the author's previous undo
    /// step when it was made with the same `merge_key` (continuous gestures).
    pub fn execute_merged(&mut self, cmd: Command, author: &str, merge_key: Option<&str>) -> Result<Response, ApiError> {
        match cmd {
            Command::Undo(_) => return self.undo_redo(author, true),
            Command::Redo(_) => return self.undo_redo(author, false),
            Command::Render(p) => return self.render(p),
            Command::Save(p) => return self.save(p),
            Command::OpenFile(_) => return Err(ApiError::Invalid("open_file is answered by the app or the MCP server, not the engine".into())),
            _ => {}
        }
        let mutation = cmd.is_mutation();
        let label = match &cmd {
            Command::Batch(b) => b.label.clone().unwrap_or_else(|| "Batch".into()),
            c => c.name().replace('_', " "),
        };
        let mut tx = Tx {
            doc: &mut self.doc,
            current_page: &mut self.current_page,
            selection: &mut self.selection,
            revert: vec![],
            refs: HashMap::new(),
            touched: vec![],
            paths_set: Default::default(),
            assets_changed: false,
        };
        let result = run(&mut tx, cmd).and_then(|v| {
            if mutation {
                check_images(&tx)?;
                normalize_vectors(&mut tx)?;
                crate::assets::resolve_bindings(&mut tx, 0)?;
                refit_groups(&mut tx)?;
                let synced_from = tx.touched.len();
                sync_instances(&mut tx)?;
                // Instances copy their component's values: resolve them in their own modes.
                crate::assets::resolve_bindings(&mut tx, synced_from)?;
                relayout(&mut tx)?;
                // Auto layout may have resized vectors: scale their paths to the new box.
                normalize_vectors(&mut tx)?;
            }
            Ok(v)
        });
        let Tx { revert, touched, .. } = tx;
        // Later changes must be reverted first.
        let revert: Vec<Op> = revert.into_iter().rev().flatten().collect();
        match result {
            Err(e) => {
                self.doc.apply_all(&revert).expect("rollback of a partial transaction");
                Err(e)
            }
            Ok(value) => {
                if mutation && !revert.is_empty() {
                    let stack = self.undo.entry(author.to_string()).or_default();
                    match stack.last_mut() {
                        Some(prev) if merge_key.is_some() && prev.merge_key.as_deref() == merge_key => {
                            // Newer changes are reverted first, then the older ones.
                            let mut merged = revert;
                            merged.append(&mut prev.revert);
                            prev.revert = merged;
                        }
                        _ => stack.push(Transaction { label: label.clone(), revert, merge_key: merge_key.map(String::from) }),
                    }
                    self.redo.remove(author);
                    self.record(author, label, touched);
                }
                self.prune_selection();
                Ok(Response::Json(value))
            }
        }
    }

    fn record(&mut self, author: &str, label: String, mut nodes: Vec<NodeId>) {
        nodes.dedup();
        self.activity_seq += 1;
        self.activity.push_back(Activity { seq: self.activity_seq, author: author.to_string(), label, nodes });
        while self.activity.len() > 64 {
            self.activity.pop_front();
        }
    }

    fn prune_selection(&mut self) {
        let doc = &self.doc;
        self.selection.retain(|id| doc.get(*id).is_some());
        if doc.get(self.current_page).is_none() {
            self.current_page = doc.pages()[0];
        }
    }

    fn undo_redo(&mut self, author: &str, undo: bool) -> Result<Response, ApiError> {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(t) = from.get_mut(author).and_then(Vec::pop) else {
            return Ok(Response::Json(json!({"done": false, "reason": format!("nothing to {}", if undo { "undo" } else { "redo" })})));
        };
        let nodes: Vec<NodeId> = t.revert.iter().map(Op::target).collect();
        match self.doc.apply_all(&t.revert) {
            Ok(inverse) => {
                to.entry(author.to_string()).or_default().push(Transaction { label: t.label.clone(), revert: inverse, merge_key: None });
                let verb = if undo { "Undo" } else { "Redo" };
                self.record(author, format!("{verb} {}", t.label), nodes);
                self.prune_selection();
                Ok(Response::Json(json!({"done": true, "label": t.label})))
            }
            Err(e) => Err(ApiError::Invalid(format!(
                "can't {} '{}': {e} (the affected layers were changed since)",
                if undo { "undo" } else { "redo" },
                t.label
            ))),
        }
    }

    /// Writes the document to `path` (the engine has no file of its own: hosts
    /// that do, like the app and the headless server, answer `save` themselves).
    fn save(&self, p: SaveParams) -> Result<Response, ApiError> {
        let Some(path) = p.path else {
            return Err(ApiError::Invalid("this document has no file yet: pass a \"path\" to save to".into()));
        };
        save_document(&self.doc, std::path::Path::new(&path)).map_err(|e| ApiError::Invalid(format!("couldn't save {path}: {e}")))?;
        Ok(Response::Json(json!({"saved": path})))
    }

    fn render(&self, p: RenderParams) -> Result<Response, ApiError> {
        let id = match &p.id {
            Some(r) => {
                let id: NodeId = r.parse().map_err(ApiError::Invalid)?;
                self.doc.node(id)?;
                id
            }
            None => self.current_page,
        };
        let node = self.doc.node(id)?;
        let background = p.background.or_else(|| (node.kind == NodeKind::Page).then(|| page_background(&self.doc, id)));
        let export = fg_render::cpu::export_png(&self.doc, id, p.scale.unwrap_or(1.0), p.max_dimension.unwrap_or(1600), background)
            .map_err(|e| ApiError::Render(e.to_string()))?;
        Ok(Response::Image { png: export.png, width: export.width, height: export.height })
    }
}

/// Canvas color of a page: its first solid fill, or the default dark canvas.
pub fn page_background(doc: &Document, page: NodeId) -> fg_model::Color {
    doc.get(page)
        .and_then(|p| p.props.fills.iter().find_map(|f| match f {
            fg_model::Paint::Solid { color, visible: true, .. } => Some(*color),
            _ => None,
        }))
        .unwrap_or(fg_model::Color::from_hex_u32(0x1E1E1E))
}

pub(crate) fn fit_text(tx: &mut Tx, id: NodeId) -> Result<(), ApiError> {
    let n = tx.doc.node(id)?;
    if n.kind != NodeKind::Text || n.props.text_auto_resize == TextAutoResize::None {
        return Ok(());
    }
    let (w, h) = fg_render::text::measure(&n.props);
    if (w, h) != (n.props.width, n.props.height) {
        tx.apply(Op::Set { id, patch: Box::new(PropsPatch { width: Some(w), height: Some(h), ..Default::default() }) })?;
    }
    Ok(())
}

fn create(tx: &mut Tx, spec: NodeSpec, parent: NodeId, index: usize, out: &mut Vec<Value>) -> Result<NodeId, ApiError> {
    if matches!(spec.kind, NodeKind::Document | NodeKind::Page) {
        return Err(ApiError::Invalid(format!("use create_page to add pages, not create_nodes with type {}", spec.kind)));
    }
    if !spec.children.is_empty() && !(spec.kind.is_frame_like() || spec.kind == NodeKind::Group) {
        return Err(ApiError::Invalid(format!("{} nodes can't have children; use a FRAME or GROUP", spec.kind)));
    }
    guard_structure(tx.doc, parent, "add layers to")?;
    if tx.doc.get(parent).is_some_and(|p| p.kind == NodeKind::ComponentSet) && spec.kind != NodeKind::Component {
        return Err(ApiError::Invalid("a COMPONENT_SET can only contain COMPONENTs (its variants)".into()));
    }
    if spec.kind == NodeKind::Instance && spec.children.is_empty() {
        // {"type": "INSTANCE", "component_id": "1:2", ...overrides}
        let Some(Some(comp)) = spec.props.component_id else {
            return Err(ApiError::Invalid("an INSTANCE needs \"component_id\" (or use create_instance)".into()));
        };
        let comp = resolve_variant(tx.doc, comp, None)?;
        let id = instantiate(tx, comp, parent, index)?;
        let mut patch = spec.props.clone();
        patch.component_id = None;
        crate::assets::validate_bindings(tx.doc, NodeKind::Instance, &mut patch)?;
        // Properties given at creation are local choices: keep them as overrides.
        if let Value::Object(m) = serde_json::to_value(&patch).expect("serializable") {
            let keys: Vec<String> = m.keys().filter(|k| !ROOT_OWN.contains(&k.as_str())).cloned().collect();
            if !keys.is_empty() {
                patch.overridden = Some(keys);
            }
        }
        if !patch.is_empty() {
            tx.apply(Op::Set { id, patch: Box::new(patch) })?;
        }
        if let Some(r) = &spec.reference {
            tx.refs.insert(r.trim_start_matches('$').to_string(), id);
        }
        out.push(json!({"id": id.to_string(), "type": "INSTANCE", "name": tx.doc.node(id)?.props.name}));
        return Ok(id);
    }
    let mut spec = spec;
    crate::assets::validate_bindings(tx.doc, spec.kind, &mut spec.props)?;
    let id = tx.doc.alloc_id();
    let mut props = spec.kind.default_props();
    props.apply(&spec.props);
    if spec.kind == NodeKind::Text {
        if spec.props.name.is_none() && !props.characters.is_empty() {
            props.name = text_layer_name(&props.characters);
        }
        props.text_style_ranges = fg_model::text_style::normalize(&props.text_style_ranges, &props);
    }
    tx.apply(Op::Insert { id, kind: spec.kind, parent, index, props: Box::new(props) })?;
    fit_text(tx, id)?;
    if let Some(r) = &spec.reference {
        let name = r.trim_start_matches('$').to_string();
        if tx.refs.insert(name.clone(), id).is_some() {
            return Err(ApiError::Invalid(format!("ref '{name}' is defined twice")));
        }
    }
    let mut entry = json!({"id": id.to_string(), "type": spec.kind.as_str(), "name": tx.doc.node(id)?.props.name});
    if let Some(r) = spec.reference {
        entry["ref"] = r.into();
    }
    let mut children = vec![];
    for c in spec.children {
        create(tx, c, id, usize::MAX, &mut children)?;
    }
    if !children.is_empty() {
        entry["children"] = children.into();
    }
    out.push(entry);
    Ok(id)
}

/// Figma names text layers after their content.
fn text_layer_name(characters: &str) -> String {
    let flat: String = characters.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut name: String = flat.chars().take(64).collect();
    if name.is_empty() {
        name = "Text".into();
    }
    name
}

/// Text layer edits: style ranges follow changes of `characters` and stay
/// valid; layers still named after their content are renamed (Figma's
/// auto rename).
fn text_patch(old: &fg_model::Props, patch: &mut PropsPatch) {
    use fg_model::text_style;
    if let Some(chars) = &patch.characters {
        if patch.text_style_ranges.is_none() && !old.text_style_ranges.is_empty() {
            patch.text_style_ranges = Some(text_style::adjust_for_edit(&old.text_style_ranges, &old.characters, chars));
        }
        let auto_named = old.name == text_layer_name(&old.characters) || (old.characters.is_empty() && old.name == "Text");
        if patch.name.is_none() && auto_named {
            patch.name = Some(text_layer_name(chars));
        }
    }
    let mut new = old.clone();
    new.apply(patch);
    if !new.text_style_ranges.is_empty() {
        let norm = text_style::normalize(&new.text_style_ranges, &new);
        if norm != new.text_style_ranges {
            patch.text_style_ranges = Some(norm);
        }
    }
}

/// Copies a subtree as new nodes under `parent` at `index`; returns the new root id.
/// Writes `doc` as a .fgm file: next to the target first, then renamed over it,
/// so a crash never leaves a broken file.
pub fn save_document(doc: &Document, path: &std::path::Path) -> std::io::Result<()> {
    let tmp = path.with_extension("fgm.saving");
    std::fs::write(&tmp, doc.to_bytes()).and_then(|_| std::fs::rename(&tmp, path)).inspect_err(|_| {
        std::fs::remove_file(&tmp).ok();
    })
}

fn copy_subtree(tx: &mut Tx, src: NodeId, parent: NodeId, index: usize, offset: (f64, f64)) -> Result<NodeId, ApiError> {
    let n = tx.doc.node(src)?.clone();
    let id = tx.doc.alloc_id();
    let mut props = n.props.clone();
    props.x += offset.0;
    props.y += offset.1;
    tx.apply(Op::Insert { id, kind: n.kind, parent, index, props: Box::new(props) })?;
    for c in n.children {
        copy_subtree(tx, c, id, usize::MAX, (0.0, 0.0))?;
    }
    Ok(id)
}

/// Bounds of a node's box in its parent's coordinates.
/// Bounding box (x0, y0, x1, y1) of a path from fg-render.
fn vello_shape_bbox(p: &fg_render::boolean::Path) -> (f64, f64, f64, f64) {
    use fg_render::boolean::Shape as _;
    let b = p.bounding_box();
    (b.x0, b.y0, b.x1, b.y1)
}

fn bounds_in_parent(n: &fg_model::Node) -> kurbo::Rect {
    n.local_transform().transform_rect_bbox(n.local_rect())
}

/// Groups always hug their children (like Figma): after a change, resize
/// affected groups and shift their children so nothing moves on screen.
/// Groups left empty are removed.
fn refit_groups(tx: &mut Tx) -> Result<(), ApiError> {
    let mut groups: Vec<NodeId> = vec![];
    for id in tx.touched.clone() {
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(n) = tx.doc.get(c) else { break };
            if matches!(n.kind, NodeKind::Group | NodeKind::BooleanOperation) && !groups.contains(&c) {
                groups.push(c);
            }
            cur = n.parent;
        }
    }
    // Deepest first so nested groups are fitted before their parents.
    groups.sort_by_cached_key(|g| std::cmp::Reverse(depth(tx.doc, *g)));
    for g in groups {
        let Some(n) = tx.doc.get(g) else { continue };
        if n.children.is_empty() {
            tx.apply(Op::Remove { id: g })?;
            continue;
        }
        if n.props.rotation != 0.0 {
            continue; // rotated groups keep their box (rare; avoids skewing children)
        }
        let children_union = n
            .children
            .iter()
            .filter_map(|c| tx.doc.get(*c))
            .map(bounds_in_parent)
            .reduce(|a, b| a.union(b))
            .expect("non-empty");
        // Booleans fit their result (like Figma), unless it's empty.
        let union = if n.kind == NodeKind::BooleanOperation {
            use fg_render::boolean::boolean_path;
            let path = boolean_path(tx.doc, n);
            if path.elements().is_empty() {
                children_union
            } else {
                let b = vello_shape_bbox(&path);
                kurbo::Rect::new(round3(b.0), round3(b.1), round3(b.2), round3(b.3))
            }
        } else {
            children_union
        };
        let (gx, gy, gw, gh) = (n.props.x, n.props.y, n.props.width, n.props.height);
        if union.x0 == 0.0 && union.y0 == 0.0 && union.width() == gw && union.height() == gh {
            continue;
        }
        let children = n.children.clone();
        for c in children {
            let cp = &tx.doc.node(c)?.props;
            let patch = PropsPatch { x: Some(cp.x - union.x0), y: Some(cp.y - union.y0), ..Default::default() };
            let inv = tx.doc.apply(&Op::Set { id: c, patch: Box::new(patch) })?;
            tx.revert.push(inv);
        }
        let patch = PropsPatch {
            x: Some(gx + union.x0),
            y: Some(gy + union.y0),
            width: Some(union.width()),
            height: Some(union.height()),
            ..Default::default()
        };
        let inv = tx.doc.apply(&Op::Set { id: g, patch: Box::new(patch) })?;
        tx.revert.push(inv);
    }
    Ok(())
}

// ---- Components and instances -------------------------------------------------
//
// An instance's children are real nodes, each pointing at the node it mirrors
// in the main component (`component_source`). Editing a property inside an
// instance records it in `overridden`; when the main component changes, every
// non-overridden property, the children list and their order are synced.

/// Nearest enclosing instance (strictly above `id`).
fn enclosing_instance(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut cur = doc.get(id)?.parent;
    while let Some(p) = cur {
        let n = doc.get(p)?;
        if n.kind == NodeKind::Instance {
            return Some(p);
        }
        cur = n.parent;
    }
    None
}

/// Top-most instance containing `id` (or `id` itself if it's a top-level instance).
fn outermost_instance(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut found = doc.get(id).filter(|n| n.kind == NodeKind::Instance).map(|_| id);
    let mut cur = doc.get(id)?.parent;
    while let Some(p) = cur {
        let n = doc.get(p)?;
        if n.kind == NodeKind::Instance {
            found = Some(p);
        }
        cur = n.parent;
    }
    found
}

/// Main component containing `id` (inclusive).
fn component_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = doc.get(c)?;
        if n.kind == NodeKind::Component {
            return Some(c);
        }
        cur = n.parent;
    }
    None
}

/// Instances mirror their component's structure: layers can't be added,
/// removed or moved inside them.
fn guard_structure(doc: &Document, id: NodeId, action: &str) -> Result<(), ApiError> {
    let inst = if doc.get(id).is_some_and(|n| n.kind == NodeKind::Instance) { Some(id) } else { enclosing_instance(doc, id) };
    if let Some(inst) = inst {
        let comp = doc.get(inst).and_then(|n| n.props.component_id).map_or("?".into(), |c| c.to_string());
        return Err(ApiError::Invalid(format!(
            "can't {action} {id}: it's inside instance {inst}, whose structure comes from main component {comp}. \
             Edit the main component, hide layers with \"visible\": false, or detach_instance first."
        )));
    }
    Ok(())
}

/// Copies `src` (from a main component) under `parent` as mirrored layers.
fn copy_mirrored(tx: &mut Tx, src: NodeId, parent: NodeId, index: usize) -> Result<NodeId, ApiError> {
    let n = tx.doc.node(src)?.clone();
    let id = tx.doc.alloc_id();
    let mut props = n.props.clone();
    props.component_source = Some(src);
    props.overridden.clear();
    tx.apply(Op::Insert { id, kind: n.kind, parent, index, props: Box::new(props) })?;
    for c in n.children {
        copy_mirrored(tx, c, id, usize::MAX)?;
    }
    Ok(id)
}

/// For a component set (or a variant), the variant to instantiate.
fn resolve_variant(doc: &Document, id: NodeId, wanted: Option<&crate::variants::VariantProps>) -> Result<NodeId, ApiError> {
    use crate::variants;
    let n = doc.node(id)?;
    let set = match n.kind {
        NodeKind::ComponentSet => id,
        NodeKind::Component => match (variants::set_of(doc, id), wanted) {
            (Some(set), Some(_)) => set,
            _ => return Ok(id),
        },
        _ => return Ok(id),
    };
    let all = variants::variants(doc, set);
    let Some((first, _)) = all.first() else {
        return Err(ApiError::Invalid(format!("component set {set} has no variants")));
    };
    match wanted {
        None => Ok(*first),
        Some(w) => {
            let opts = variants::options(doc, set);
            for (k, v) in w {
                match opts.get(k) {
                    None => return Err(ApiError::Invalid(format!("unknown variant property '{k}'; available: {}", opts.keys().cloned().collect::<Vec<_>>().join(", ")))),
                    Some(vals) if !vals.contains(v) => return Err(ApiError::Invalid(format!("'{k}' has no value '{v}'; available: {}", vals.join(", ")))),
                    _ => {}
                }
            }
            let base = all.first().map(|(_, p)| p.clone()).unwrap_or_default();
            let mut merged = base;
            merged.extend(w.clone());
            let changed: Vec<String> = w.keys().cloned().collect();
            variants::find(doc, set, &merged, &changed).ok_or_else(|| ApiError::Invalid("no matching variant".into()))
        }
    }
}

/// Creates an instance of `comp` under `parent`.
fn instantiate(tx: &mut Tx, comp: NodeId, parent: NodeId, index: usize) -> Result<NodeId, ApiError> {
    let c = tx.doc.node(comp)?.clone();
    if c.kind != NodeKind::Component {
        return Err(ApiError::Invalid(format!("{comp} is a {}, not a COMPONENT", c.kind)));
    }
    if tx.doc.is_ancestor(comp, parent) {
        return Err(ApiError::Invalid("a component can't contain an instance of itself".into()));
    }
    let id = tx.doc.alloc_id();
    let mut props = c.props.clone();
    props.component_id = Some(comp);
    props.component_source = None;
    props.overridden.clear();
    props.x = 0.0;
    props.y = 0.0;
    tx.apply(Op::Insert { id, kind: NodeKind::Instance, parent, index, props: Box::new(props) })?;
    for ch in c.children {
        copy_mirrored(tx, ch, id, usize::MAX)?;
    }
    Ok(id)
}

const NEVER_SYNCED: &[&str] = &["component_id", "component_source", "overridden", "component_properties"];

/// Where a component's exposed properties are defined: its set, if it's a variant.
pub(crate) fn property_owner(doc: &Document, comp: NodeId) -> NodeId {
    crate::variants::set_of(doc, comp).unwrap_or(comp)
}

/// First layer named `name` below `root`.
pub(crate) fn find_layer(doc: &Document, root: NodeId, name: &str) -> Option<NodeId> {
    doc.descendants(root).into_iter().skip(1).find(|id| doc.get(*id).is_some_and(|n| n.props.name == name))
}

/// Property definitions that apply to an instance.
pub(crate) fn instance_property_defs(doc: &Document, inst: NodeId) -> Vec<fg_model::ComponentProperty> {
    doc.get(inst)
        .and_then(|n| n.props.component_id)
        .and_then(|c| doc.get(property_owner(doc, c)))
        .map(|o| o.props.component_properties.clone())
        .unwrap_or_default()
}

/// Current property values of an instance, read from the bound layers.
pub fn instance_property_values(doc: &Document, inst: NodeId) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for def in instance_property_defs(doc, inst) {
        let Some(layer) = find_layer(doc, inst, &def.layer).and_then(|l| doc.get(l)) else { continue };
        let v = match def.kind {
            fg_model::ComponentPropertyKind::Text => Value::from(layer.props.characters.clone()),
            fg_model::ComponentPropertyKind::Boolean => Value::from(layer.props.visible),
            fg_model::ComponentPropertyKind::InstanceSwap => layer.props.component_id.map_or(Value::Null, |c| c.to_string().into()),
        };
        out.insert(def.name, v);
    }
    out
}
/// The instance root keeps its own placement.
const ROOT_OWN: &[&str] = &["x", "y", "rotation", "layout_positioning", "layout_sizing_horizontal", "layout_sizing_vertical", "explicit_variable_modes"];

fn props_map(p: &fg_model::Props) -> serde_json::Map<String, Value> {
    match serde_json::to_value(p.to_patch()).expect("serializable") {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// Copies non-overridden properties from `src` to `target`.
fn sync_props(tx: &mut Tx, target: NodeId, src: NodeId, root: bool) -> Result<(), ApiError> {
    let t = tx.doc.node(target)?.clone();
    let sn = tx.doc.node(src)?.clone();
    if !root && t.kind != sn.kind {
        let inv = tx.doc.apply(&Op::SetKind { id: target, kind: sn.kind })?;
        tx.revert.push(inv);
    }
    let mut smap = props_map(&sn.props);
    let tmap = props_map(&t.props);
    // A resized instance: its layers follow their constraints (like Figma).
    if !root
        && let (Some(tp), Some(sp)) = (t.parent, sn.parent)
        && !(is_auto_layout(tx.doc, tp) && sn.props.layout_positioning == LayoutPositioning::Auto)
    {
        let (tpn, spn) = (tx.doc.node(tp)?, tx.doc.node(sp)?);
        let (old, new) = ((spn.props.width, spn.props.height), (tpn.props.width, tpn.props.height));
        if old != new {
            let q = &sn.props;
            let cons = if spn.kind == NodeKind::Group {
                fg_model::Constraints { horizontal: fg_model::ConstraintType::Scale, vertical: fg_model::ConstraintType::Scale }
            } else {
                q.constraints
            };
            let (x, y, w, h) = constrained(cons, (q.x, q.y, q.width, q.height), old, new);
            for (k, v) in [("x", x), ("y", y), ("width", w), ("height", h)] {
                smap.insert(k.into(), json!(round2(v)));
            }
        }
    }
    let mut patch = serde_json::Map::new();
    // Auto-sized text measures itself (its content may be overridden).
    let auto_text = t.kind == NodeKind::Text && sn.props.text_auto_resize != fg_model::TextAutoResize::None;
    // A nested instance keeps its layer name when swapped (properties bind to it by name).
    let nested_root = root && enclosing_instance(tx.doc, target).is_some();
    for (k, v) in smap {
        if NEVER_SYNCED.contains(&k.as_str()) || (root && ROOT_OWN.contains(&k.as_str())) || t.props.overridden.contains(&k) || (nested_root && k == "name") {
            continue;
        }
        if auto_text && (k == "width" && sn.props.text_auto_resize == fg_model::TextAutoResize::WidthAndHeight || k == "height") {
            continue;
        }
        if tmap.get(&k) != Some(&v) {
            patch.insert(k, v);
        }
    }
    // Instances of variants are named after their set (like Figma).
    if root
        && !nested_root
        && !t.props.overridden.iter().any(|k| k == "name")
        && let Some(set) = crate::variants::set_of(tx.doc, src)
    {
        let set_name = tx.doc.node(set)?.props.name.clone();
        if t.props.name != set_name {
            patch.insert("name".into(), set_name.into());
        } else {
            patch.remove("name");
        }
    }
    if !patch.is_empty() {
        let patch: PropsPatch = serde_json::from_value(Value::Object(patch)).expect("valid patch");
        let inv = tx.doc.apply(&Op::Set { id: target, patch: Box::new(patch) })?;
        tx.revert.push(inv);
    }
    if auto_text {
        let props = tx.doc.node(target)?.props.clone();
        let (w, h) = fg_render::text::measure(&props);
        set_box(tx, target, None, None, Some(w), Some(h))?;
    }
    Ok(())
}

/// Makes `target`'s children mirror `src`'s: same layers, same order.
fn sync_children(tx: &mut Tx, target: NodeId, src: NodeId) -> Result<(), ApiError> {
    let s_children = tx.doc.node(src)?.children.clone();
    let t_children = tx.doc.node(target)?.children.clone();
    let mut map: HashMap<NodeId, NodeId> = HashMap::new();
    let mut unmatched: Vec<NodeId> = vec![];
    for c in &t_children {
        match tx.doc.node(*c)?.props.component_source {
            Some(s) if s_children.contains(&s) && !map.contains_key(&s) => {
                map.insert(s, *c);
            }
            _ => unmatched.push(*c),
        }
    }
    // After a swap (e.g. another variant), reuse layers with the same name
    // and type so their overrides survive, like Figma.
    for s in &s_children {
        if map.contains_key(s) {
            continue;
        }
        let sn = tx.doc.node(*s)?.clone();
        if let Some(pos) = unmatched.iter().position(|c| tx.doc.get(*c).is_some_and(|n| n.props.name == sn.props.name && n.kind == sn.kind)) {
            let c = unmatched.remove(pos);
            let inv = tx.doc.apply(&Op::Set { id: c, patch: Box::new(PropsPatch { component_source: Some(Some(*s)), ..Default::default() }) })?;
            tx.revert.push(inv);
            map.insert(*s, c);
        }
    }
    for c in unmatched {
        let inv = tx.doc.apply(&Op::Remove { id: c })?;
        tx.revert.push(inv);
    }
    for (i, s) in s_children.iter().enumerate() {
        match map.get(s).copied() {
            Some(c) if tx.doc.get(c).is_some_and(|n| n.kind == NodeKind::Instance && n.props.overridden.iter().any(|k| k == "component_id")) => {
                // Swapped nested instance: mirrors its new component, not the outer one.
                sync_instance(tx, c)?;
                let pos = tx.doc.node(target)?.children.iter().position(|x| *x == c);
                if pos != Some(i) {
                    let inv = tx.doc.apply(&Op::Move { id: c, parent: target, index: i })?;
                    tx.revert.push(inv);
                }
            }
            Some(c) => {
                sync_props(tx, c, *s, false)?;
                sync_children(tx, c, *s)?;
                let pos = tx.doc.node(target)?.children.iter().position(|x| *x == c);
                if pos != Some(i) {
                    let inv = tx.doc.apply(&Op::Move { id: c, parent: target, index: i })?;
                    tx.revert.push(inv);
                }
            }
            None => {
                copy_mirrored(tx, *s, target, i)?;
            }
        }
    }
    Ok(())
}

fn sync_instance(tx: &mut Tx, inst: NodeId) -> Result<(), ApiError> {
    let Some(comp) = tx.doc.get(inst).and_then(|n| n.props.component_id) else { return Ok(()) };
    if tx.doc.get(comp).is_none_or(|c| c.kind != NodeKind::Component) {
        return Ok(()); // main component deleted: the instance keeps its last state
    }
    sync_props(tx, inst, comp, true)?;
    sync_children(tx, inst, comp)?;
    Ok(())
}

/// Brings instances up to date after a change: instances of edited
/// components (propagating through nested components) and instances whose
/// own layers were edited (overrides, swaps, resets).
fn sync_instances(tx: &mut Tx) -> Result<(), ApiError> {
    let mut queue: Vec<NodeId> = vec![];
    let mut direct: Vec<NodeId> = vec![];
    for id in tx.touched.clone() {
        if tx.doc.get(id).is_none() {
            continue;
        }
        if let Some(c) = component_of(tx.doc, id)
            && !queue.contains(&c)
        {
            queue.push(c);
        }
        if let Some(i) = outermost_instance(tx.doc, id)
            && !direct.contains(&i)
        {
            direct.push(i);
        }
    }
    if queue.is_empty() && direct.is_empty() {
        return Ok(());
    }
    let mut done = std::collections::HashSet::new();
    let mut synced = vec![];
    let mut rounds = 0;
    while let Some(comp) = queue.pop() {
        rounds += 1;
        if !done.insert(comp) || rounds > 256 {
            continue;
        }
        // Nested instances are synced through their outer instance.
        let instances: Vec<NodeId> = tx
            .doc
            .descendants(NodeId::ROOT)
            .into_iter()
            .filter(|i| tx.doc.get(*i).is_some_and(|n| n.kind == NodeKind::Instance && n.props.component_id == Some(comp)))
            .filter(|i| {
                enclosing_instance(tx.doc, *i).is_none()
                    || tx.doc.get(*i).is_some_and(|n| n.props.overridden.iter().any(|k| k == "component_id"))
            })
            .collect();
        for inst in instances {
            sync_instance(tx, inst)?;
            synced.push(inst);
            if let Some(outer) = tx.doc.get(inst).and_then(|n| n.parent).and_then(|p| component_of(tx.doc, p)) {
                queue.push(outer);
            }
        }
    }
    for inst in direct {
        if !synced.contains(&inst) {
            sync_instance(tx, inst)?;
            synced.push(inst);
        }
    }
    tx.touched.extend(synced);
    Ok(())
}

// ---- Auto layout --------------------------------------------------------------
//
// Auto layout frames position (and optionally size) their children. Results
// are written as ordinary x/y/width/height changes inside the same
// transaction, so they're undoable, visible to agents and need no special
// handling in the renderer.

use fg_model::{CounterAlign, LayoutMode, LayoutPositioning, LayoutSizing, PrimaryAlign};

fn is_auto_layout(doc: &Document, id: NodeId) -> bool {
    doc.get(id).is_some_and(|n| n.kind.is_frame_like() && n.props.layout_mode != LayoutMode::None)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Sets x/y/width/height on a node if they changed, recording undo info.
fn set_box(tx: &mut Tx, id: NodeId, x: Option<f64>, y: Option<f64>, w: Option<f64>, h: Option<f64>) -> Result<(), ApiError> {
    let p = &tx.doc.node(id)?.props;
    let changed = |new: Option<f64>, old: f64| new.map(round2).filter(|v| (v - old).abs() > 0.001);
    let patch = PropsPatch {
        x: changed(x, p.x),
        y: changed(y, p.y),
        width: changed(w.map(|v| v.max(0.0)), p.width),
        height: changed(h.map(|v| v.max(0.0)), p.height),
        ..Default::default()
    };
    if patch.is_empty() {
        return Ok(());
    }
    let inv = tx.doc.apply(&Op::Set { id, patch: Box::new(patch) })?;
    tx.revert.push(inv);
    Ok(())
}

/// Re-runs auto layout for every layout tree touched by this transaction.
fn relayout(tx: &mut Tx) -> Result<(), ApiError> {
    let mut roots: Vec<NodeId> = vec![];
    for id in tx.touched.clone() {
        if tx.doc.get(id).is_none() {
            continue;
        }
        // Hug sizes propagate upward through nested auto layout frames.
        let mut root = id;
        while let Some(p) = tx.doc.get(root).and_then(|n| n.parent) {
            if !is_auto_layout(tx.doc, p) {
                break;
            }
            root = p;
        }
        if (is_auto_layout(tx.doc, root) || tx.doc.get(root).is_some_and(|n| !n.children.is_empty())) && !roots.contains(&root) {
            roots.push(root);
        }
    }
    for r in roots {
        arrange(tx, r, 0)?;
    }
    Ok(())
}

/// Lays out `id`'s subtree: children first (their hug sizes), then `id`
/// itself, then children again if `id` changed their size (FILL).
fn arrange(tx: &mut Tx, id: NodeId, depth: usize) -> Result<(), ApiError> {
    if depth > 64 {
        return Ok(());
    }
    let Some(node) = tx.doc.get(id) else { return Ok(()) };
    let children = node.children.clone();
    for c in &children {
        if tx.doc.get(*c).is_some_and(|n| !n.children.is_empty()) {
            arrange(tx, *c, depth + 1)?;
        }
    }
    if !is_auto_layout(tx.doc, id) {
        return Ok(());
    }
    let refills = layout_frame(tx, id)?;
    for c in refills {
        if tx.doc.get(c).is_some_and(|n| !n.children.is_empty()) {
            arrange(tx, c, depth + 1)?;
        }
    }
    Ok(())
}

// ---- Constraints ----------------------------------------------------------------

/// A child's new box (x, y, w, h) when its frame goes from `old` to `new` size.
fn constrained(c: fg_model::Constraints, b: (f64, f64, f64, f64), old: (f64, f64), new: (f64, f64)) -> (f64, f64, f64, f64) {
    use fg_model::ConstraintType as C;
    let axis = |t: C, pos: f64, size: f64, old: f64, new: f64| match t {
        C::Min => (pos, size),
        C::Max => (pos + new - old, size),
        C::Center => (pos + (new - old) / 2.0, size),
        C::Stretch => (pos, (size + new - old).max(0.0)),
        C::Scale if old > 0.0 => (pos * new / old, size * new / old),
        C::Scale => (pos, size),
    };
    let (x, w) = axis(c.horizontal, b.0, b.2, old.0, new.0);
    let (y, h) = axis(c.vertical, b.1, b.3, old.1, new.1);
    (x, y, w, h)
}

/// After a frame was resized from `old`, moves/resizes its children by their
/// constraints (auto layout flow children are left to the layout; instances
/// follow their component through `sync_props`).
fn resize_children(tx: &mut Tx, id: NodeId, old: (f64, f64), depth: usize) -> Result<(), ApiError> {
    let n = tx.doc.node(id)?.clone();
    let new = (n.props.width, n.props.height);
    if depth > 32 || old == new || n.kind == NodeKind::Instance || !(n.kind.is_frame_like() || n.kind == NodeKind::Group) {
        return Ok(());
    }
    let auto = is_auto_layout(tx.doc, id);
    for c in n.children {
        let cn = tx.doc.node(c)?.clone();
        if auto && cn.props.layout_positioning == LayoutPositioning::Auto {
            continue;
        }
        let q = &cn.props;
        // Inside groups everything scales with the group.
        let cons = if n.kind == NodeKind::Group {
            fg_model::Constraints { horizontal: fg_model::ConstraintType::Scale, vertical: fg_model::ConstraintType::Scale }
        } else {
            q.constraints
        };
        let (x, y, w, h) = constrained(cons, (q.x, q.y, q.width, q.height), old, new);
        if cn.kind == NodeKind::Text && (w - q.width).abs() > 0.001 && q.text_auto_resize == TextAutoResize::WidthAndHeight {
            let inv = tx.doc.apply(&Op::Set { id: c, patch: Box::new(PropsPatch { text_auto_resize: Some(TextAutoResize::Height), ..Default::default() }) })?;
            tx.revert.push(inv);
        }
        set_box(tx, c, Some(x), Some(y), Some(w), Some(h))?;
        tx.touched.push(c);
        if cn.kind == NodeKind::Text {
            fit_text(tx, c)?;
        } else if !cn.children.is_empty() {
            resize_children(tx, c, (q.width, q.height), depth + 1)?;
        }
    }
    Ok(())
}

fn clamp_size(v: f64, (min, max): (Option<f64>, Option<f64>)) -> f64 {
    let v = max.map_or(v, |m| v.min(m));
    min.map_or(v, |m| v.max(m)).max(0.0)
}

/// Splits `sizes` (main-axis lengths) into rows that fit `inner` with `gap`.
fn wrap_lines(sizes: &[f64], inner: f64, gap: f64) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = vec![];
    let mut used = 0.0;
    for (i, s) in sizes.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if used + gap + s <= inner + 0.001 => {
                line.push(i);
                used += gap + s;
            }
            _ => {
                lines.push(vec![i]);
                used = *s;
            }
        }
    }
    if lines.is_empty() {
        lines.push(vec![]);
    }
    lines
}

/// Shares `free` among FILL items, respecting their min/max (items that hit a
/// limit keep it and the rest share what's left).
fn share_fill(free: f64, items: &[(usize, (Option<f64>, Option<f64>))], out: &mut [f64]) {
    let mut pool: Vec<(usize, (Option<f64>, Option<f64>))> = items.to_vec();
    let mut free = free;
    while !pool.is_empty() {
        let share = (free / pool.len() as f64).max(0.0);
        match pool.iter().position(|(_, lim)| (clamp_size(share, *lim) - share).abs() > 1e-9) {
            Some(k) => {
                let (i, lim) = pool.remove(k);
                out[i] = clamp_size(share, lim);
                free -= out[i];
            }
            None => {
                for (i, _) in &pool {
                    out[*i] = share;
                }
                break;
            }
        }
    }
}

/// Positions the children of one auto layout frame and applies HUG/FILL,
/// min/max sizes and wrapping. Returns the children whose size changed
/// (they need their own pass).
fn layout_frame(tx: &mut Tx, id: NodeId) -> Result<Vec<NodeId>, ApiError> {
    use fg_model::{AlignContent, LayoutWrap, Props};
    let f = tx.doc.node(id)?.clone();
    let p = &f.props;
    let horizontal = p.layout_mode == LayoutMode::Horizontal;
    let nodes: Vec<fg_model::Node> = f
        .children
        .iter()
        .filter_map(|c| tx.doc.get(*c))
        .filter(|n| n.props.visible && n.props.layout_positioning == LayoutPositioning::Auto)
        .cloned()
        .collect();
    let mc = |w: f64, h: f64| if horizontal { (w, h) } else { (h, w) };
    // (main, cross) limits of a layer.
    let lim = |q: &Props| {
        if horizontal {
            ((q.min_width, q.max_width), (q.min_height, q.max_height))
        } else {
            ((q.min_height, q.max_height), (q.min_width, q.max_width))
        }
    };
    let (pad_main0, pad_main1, pad_cross0, pad_cross1) = if horizontal {
        (p.padding_left, p.padding_right, p.padding_top, p.padding_bottom)
    } else {
        (p.padding_top, p.padding_bottom, p.padding_left, p.padding_right)
    };
    let (sizing_main, sizing_cross) = if horizontal {
        (p.layout_sizing_horizontal, p.layout_sizing_vertical)
    } else {
        (p.layout_sizing_vertical, p.layout_sizing_horizontal)
    };
    let child_sizing = |n: &fg_model::Node| {
        if horizontal {
            (n.props.layout_sizing_horizontal, n.props.layout_sizing_vertical)
        } else {
            (n.props.layout_sizing_vertical, n.props.layout_sizing_horizontal)
        }
    };
    let (flim_main, flim_cross) = lim(p);
    let n = nodes.len();
    let gap = p.item_spacing;
    let wrap = horizontal && p.layout_wrap == LayoutWrap::Wrap && sizing_main != LayoutSizing::Hug;
    let base: Vec<(f64, f64)> = nodes.iter().map(|c| mc(c.props.width, c.props.height)).collect();
    let fill_main: Vec<bool> = nodes.iter().map(|c| sizing_main != LayoutSizing::Hug && child_sizing(c).0 == LayoutSizing::Fill).collect();
    let fill_cross: Vec<bool> = nodes.iter().map(|c| sizing_cross != LayoutSizing::Hug && child_sizing(c).1 == LayoutSizing::Fill).collect();

    // Main sizes: own size (within limits), FILL children share each row's free space.
    let mut mains: Vec<f64> = nodes.iter().zip(&base).map(|(c, s)| clamp_size(s.0, lim(&c.props).0)).collect();
    let mut fw_main = mc(p.width, p.height).0;
    if sizing_main == LayoutSizing::Hug {
        fw_main = pad_main0 + pad_main1 + gap * n.saturating_sub(1) as f64 + mains.iter().sum::<f64>();
    }
    fw_main = clamp_size(fw_main, flim_main);
    let inner_main = (fw_main - pad_main0 - pad_main1).max(0.0);
    let lines = if wrap {
        // FILL children wrap at their minimum width.
        let flow_sizes: Vec<f64> = (0..n).map(|i| if fill_main[i] { lim(&nodes[i].props).0 .0.unwrap_or(0.0) } else { mains[i] }).collect();
        wrap_lines(&flow_sizes, inner_main, gap)
    } else {
        vec![(0..n).collect::<Vec<_>>()]
    };
    for line in &lines {
        let fills: Vec<(usize, (Option<f64>, Option<f64>))> = line.iter().filter(|i| fill_main[**i]).map(|i| (*i, lim(&nodes[*i].props).0)).collect();
        if !fills.is_empty() {
            let fixed: f64 = line.iter().filter(|i| !fill_main[**i]).map(|i| mains[*i]).sum();
            share_fill(inner_main - gap * line.len().saturating_sub(1) as f64 - fixed, &fills, &mut mains);
        }
    }

    // Cross size of the frame (before children, for FILL across).
    let mut fw_cross = clamp_size(mc(p.width, p.height).1, flim_cross);
    let inner_cross_fixed = (fw_cross - pad_cross0 - pad_cross1).max(0.0);

    // Apply sizes. Text whose width is set by the layout re-wraps: measure its height.
    let mut refills = vec![];
    let mut actual: Vec<(f64, f64)> = Vec::with_capacity(n);
    for (i, cn) in nodes.iter().enumerate() {
        let cross = if fill_cross[i] && !wrap { clamp_size(inner_cross_fixed, lim(&cn.props).1) } else { clamp_size(base[i].1, lim(&cn.props).1) };
        let (cw, ch) = if horizontal { (mains[i], cross) } else { (cross, mains[i]) };
        let width_driven = (cw - cn.props.width).abs() > 0.001;
        let (w, h) = if cn.kind == fg_model::NodeKind::Text && width_driven {
            let mut props = cn.props.clone();
            props.width = cw;
            if props.text_auto_resize == fg_model::TextAutoResize::WidthAndHeight {
                props.text_auto_resize = fg_model::TextAutoResize::Height;
                let inv = tx.doc.apply(&Op::Set { id: cn.id, patch: Box::new(PropsPatch { text_auto_resize: Some(props.text_auto_resize), ..Default::default() }) })?;
                tx.revert.push(inv);
            }
            let (_, h) = fg_render::text::measure(&props);
            let new_h = if horizontal && fill_cross[i] && !wrap { ch } else { h };
            set_box(tx, cn.id, None, None, Some(cw), Some(new_h))?;
            (cw, new_h)
        } else {
            if width_driven || (ch - cn.props.height).abs() > 0.001 {
                set_box(tx, cn.id, None, None, Some(cw), Some(ch))?;
                refills.push(cn.id);
            }
            (cw, ch)
        };
        actual.push(mc(w, h));
    }

    // Rows (one without wrap): their cross size, FILL-across children stretch to it.
    let mut line_cross: Vec<f64> = lines
        .iter()
        .map(|l| l.iter().filter(|i| !(wrap && fill_cross[**i])).map(|i| actual[*i].1).fold(0.0, f64::max))
        .collect();
    if wrap {
        for (li, line) in lines.iter().enumerate() {
            for &i in line.iter().filter(|i| fill_cross[**i]) {
                let c = clamp_size(line_cross[li], lim(&nodes[i].props).1);
                line_cross[li] = line_cross[li].max(c);
                set_box(tx, nodes[i].id, None, None, None, Some(c))?;
                actual[i].1 = c;
                refills.push(nodes[i].id);
            }
        }
    }
    let row_gap = p.counter_axis_spacing;
    let block = if wrap { line_cross.iter().sum::<f64>() + row_gap * lines.len().saturating_sub(1) as f64 } else { line_cross[0] };
    if sizing_main == LayoutSizing::Hug {
        fw_main = clamp_size(pad_main0 + pad_main1 + gap * n.saturating_sub(1) as f64 + actual.iter().map(|a| a.0).sum::<f64>(), flim_main);
    }
    if sizing_cross == LayoutSizing::Hug {
        fw_cross = clamp_size(pad_cross0 + pad_cross1 + block, flim_cross);
    }
    let inner_cross = (fw_cross - pad_cross0 - pad_cross1).max(0.0);
    let inner_main = (fw_main - pad_main0 - pad_main1).max(0.0);

    // Position rows along the cross axis, children along each row.
    let (mut row_pos, row_step) = match p.counter_axis_align_content {
        AlignContent::SpaceBetween if wrap && lines.len() > 1 => (pad_cross0, (inner_cross - line_cross.iter().sum::<f64>()) / (lines.len() - 1) as f64),
        _ if wrap => {
            let free = inner_cross - block;
            let off = match p.counter_axis_align_items {
                CounterAlign::Min => 0.0,
                CounterAlign::Center => free / 2.0,
                CounterAlign::Max => free,
            };
            (pad_cross0 + off, row_gap)
        }
        _ => (pad_cross0, 0.0),
    };
    for (li, line) in lines.iter().enumerate() {
        let lc = if wrap { line_cross[li] } else { inner_cross };
        let k = line.len();
        let sum: f64 = line.iter().map(|i| actual[*i].0).sum();
        let total = sum + gap * k.saturating_sub(1) as f64;
        let (mut cursor, step) = match p.primary_axis_align_items {
            PrimaryAlign::Min => (pad_main0, gap),
            PrimaryAlign::Center => (pad_main0 + (inner_main - total) / 2.0, gap),
            PrimaryAlign::Max => (pad_main0 + inner_main - total, gap),
            PrimaryAlign::SpaceBetween if k > 1 => (pad_main0, (inner_main - sum) / (k - 1) as f64),
            PrimaryAlign::SpaceBetween => (pad_main0, 0.0),
        };
        for &i in line {
            let cs = actual[i].1;
            let cross = row_pos
                + match p.counter_axis_align_items {
                    CounterAlign::Min => 0.0,
                    CounterAlign::Center => (lc - cs) / 2.0,
                    CounterAlign::Max => lc - cs,
                };
            let (x, y) = if horizontal { (cursor, cross) } else { (cross, cursor) };
            set_box(tx, nodes[i].id, Some(x), Some(y), None, None)?;
            cursor += actual[i].0 + step;
        }
        row_pos += lc + row_step;
    }

    let (fw, fh) = if horizontal { (fw_main, fw_cross) } else { (fw_cross, fw_main) };
    set_box(tx, id, None, None, Some(fw), Some(fh))?;
    Ok(refills)
}

fn depth(doc: &Document, mut id: NodeId) -> usize {
    let mut d = 0;
    while let Some(p) = doc.get(id).and_then(|n| n.parent) {
        d += 1;
        id = p;
    }
    d
}

/// Wraps sibling nodes in a new container of `kind` that takes the top-most
/// member's place in the stacking order. Positions on screen don't change.
fn wrap_nodes(tx: &mut Tx, refs: &[NodeRef], kind: NodeKind, name: Option<String>) -> Result<NodeId, ApiError> {
    let ids = refs.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
    let Some(first) = ids.first() else { return Err(ApiError::Invalid("nothing to group".into())) };
    let parent = tx.doc.node(*first)?.parent.ok_or(fg_model::DocumentError::Root)?;
    if enclosing_instance(tx.doc, *first).is_some() {
        guard_structure(tx.doc, *first, "group")?;
    }
    if ids.iter().any(|id| tx.doc.get(*id).and_then(|n| n.parent) != Some(parent)) {
        return Err(ApiError::Invalid("all nodes must have the same parent to be grouped".into()));
    }
    let siblings = tx.doc.node(parent)?.children.clone();
    let mut ordered: Vec<NodeId> = siblings.iter().copied().filter(|c| ids.contains(c)).collect();
    let index = siblings.iter().position(|c| Some(c) == ordered.last()).expect("member") + 1 - ordered.len();
    let union = ordered.iter().filter_map(|id| tx.doc.get(*id)).map(bounds_in_parent).reduce(|a, b| a.union(b)).expect("non-empty");
    let id = tx.doc.alloc_id();
    let mut props = kind.default_props();
    if kind == NodeKind::Frame {
        props.fills.clear();
        props.clips_content = false;
    }
    props.x = union.x0;
    props.y = union.y0;
    props.width = union.width();
    props.height = union.height();
    if let Some(name) = name {
        props.name = name;
    }
    tx.apply(Op::Insert { id, kind, parent, index, props: Box::new(props) })?;
    for c in ordered.drain(..) {
        let cp = tx.doc.node(c)?.props.clone();
        tx.apply(Op::Move { id: c, parent: id, index: usize::MAX })?;
        tx.apply(Op::Set { id: c, patch: Box::new(PropsPatch { x: Some(cp.x - union.x0), y: Some(cp.y - union.y0), ..Default::default() }) })?;
    }
    *tx.selection = vec![id];
    Ok(id)
}

/// Turns a node into a VECTOR with the same outline, keeping its id, place
/// and paints. Groups and boolean operations lose their children.
fn flatten(tx: &mut Tx, id: NodeId) -> Result<(), ApiError> {
    let n = tx.doc.node(id)?.clone();
    match n.kind {
        NodeKind::Vector => return Ok(()),
        NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::BooleanOperation | NodeKind::Group => {}
        k => return Err(ApiError::Invalid(format!("{id} is a {k}; only shapes, vectors, boolean operations and groups can be flattened"))),
    }
    if enclosing_instance(tx.doc, id).is_some() {
        guard_structure(tx.doc, id, "flatten")?;
    }
    let (path, rule) = match n.kind {
        // A group flattens to the union of its children, painted like its bottom layer.
        NodeKind::Group => {
            let mut tmp = n.clone();
            tmp.kind = NodeKind::BooleanOperation;
            tmp.props.boolean_operation = fg_model::BooleanOperation::Union;
            fg_render::cpu::outline(tx.doc, &tmp, 0.0)
        }
        _ => fg_render::cpu::outline(tx.doc, &n, 0.0),
    };
    let winding_rule = if rule == fg_render::Fill::EvenOdd { fg_model::WindingRule::Evenodd } else { fg_model::WindingRule::Nonzero };
    let mut patch = PropsPatch {
        vector_paths: Some(vec![fg_model::VectorPath { data: fg_model::path_to_svg(&path), winding_rule }]),
        corner_radius: Some(0.0),
        ..Default::default()
    };
    if n.kind == NodeKind::Group
        && let Some(bottom) = n.children.first().and_then(|c| tx.doc.get(*c))
    {
        patch.fills = Some(bottom.props.fills.clone());
        patch.strokes = Some(bottom.props.strokes.clone());
        patch.stroke_weight = Some(bottom.props.stroke_weight);
    }
    for c in n.children.iter().rev() {
        tx.apply(Op::Remove { id: *c })?;
    }
    tx.apply(Op::SetKind { id, kind: NodeKind::Vector })?;
    tx.apply(Op::Set { id, patch: Box::new(patch) })?;
    Ok(())
}

/// Image paints must point at images in the document.
fn check_images(tx: &Tx) -> Result<(), ApiError> {
    for id in &tx.touched {
        let Some(n) = tx.doc.get(*id) else { continue };
        for paint in n.props.fills.iter().chain(&n.props.strokes) {
            if let Some(img) = paint.image()
                && tx.doc.image(&img.image_hash).is_none()
            {
                return Err(ApiError::Invalid(format!(
                    "unknown image_hash '{}' on {id}: add the image with add_image first (or use create_image)",
                    img.image_hash
                )));
            }
        }
    }
    Ok(())
}

/// Keeps every vector's paths and box in agreement: the paths' bounding box
/// is (0, 0, width, height). When the paths were set, the box (x, y, size)
/// follows them, without moving them on screen; otherwise (resize, layout)
/// the paths are scaled to the box.
fn normalize_vectors(tx: &mut Tx) -> Result<(), ApiError> {
    let paths_set = std::mem::take(&mut tx.paths_set);
    let mut ids: Vec<NodeId> = tx.touched.clone();
    ids.sort();
    ids.dedup();
    for id in ids {
        let Some(n) = tx.doc.get(id).filter(|n| n.kind == NodeKind::Vector) else { continue };
        let p = n.props.clone();
        let paths = fg_model::parse_paths(&p.vector_paths).map_err(|e| ApiError::Invalid(format!("{id}: {e}")))?;
        let Some(b) = fg_model::paths_bounds(&paths) else { continue };
        // Paths are written rounded to 0.001 px: tolerate that, or every edit would rescale them a bit.
        let close = |a: f64, b: f64| (a - b).abs() < 0.01;
        let mut patch = PropsPatch::default();
        if paths_set.contains(&id) {
            if close(b.x0, 0.0) && close(b.y0, 0.0) && close(b.width(), p.width) && close(b.height(), p.height) {
                continue;
            }
            // New box at the paths' bounds, keeping them in place on screen
            // (also when rotated around the box center).
            let shift = kurbo::Affine::translate((-b.x0, -b.y0));
            let o = kurbo::Vec2::new(b.x0, b.y0);
            let c_old = kurbo::Vec2::new(p.width / 2.0, p.height / 2.0);
            let c_new = kurbo::Vec2::new(b.width() / 2.0, b.height() / 2.0);
            let rot = kurbo::Affine::rotate(p.rotation.to_radians());
            let d = rot * (o + c_new - c_old).to_point() - kurbo::Point::ORIGIN + c_old - c_new;
            patch.x = Some(round3(p.x + d.x));
            patch.y = Some(round3(p.y + d.y));
            patch.width = Some(b.width());
            patch.height = Some(b.height());
            patch.vector_paths = Some(transform_paths(&p.vector_paths, &paths, shift));
        } else {
            let sx = if b.width() > 1e-9 { p.width / b.width() } else { 1.0 };
            let sy = if b.height() > 1e-9 { p.height / b.height() } else { 1.0 };
            if close(sx, 1.0) && close(sy, 1.0) && close(b.x0, 0.0) && close(b.y0, 0.0) {
                continue;
            }
            let t = kurbo::Affine::scale_non_uniform(sx, sy) * kurbo::Affine::translate((-b.x0, -b.y0));
            patch.vector_paths = Some(transform_paths(&p.vector_paths, &paths, t));
            // Degenerate axes (straight lines) keep their size.
            patch.width = Some(b.width() * sx);
            patch.height = Some(b.height() * sy);
        }
        tx.apply(Op::Set { id, patch: Box::new(patch) })?;
    }
    tx.paths_set.clear();
    Ok(())
}

/// New order of `children` (bottom to top) after restacking `ids` among them.
fn restack(children: &[NodeId], ids: &[NodeId], order: ReorderKind) -> Vec<NodeId> {
    let sel = |c: &NodeId| ids.contains(c);
    match order {
        ReorderKind::BringToFront => children.iter().filter(|c| !sel(c)).chain(children.iter().filter(|c| sel(c))).copied().collect(),
        ReorderKind::SendToBack => children.iter().filter(|c| sel(c)).chain(children.iter().filter(|c| !sel(c))).copied().collect(),
        ReorderKind::BringForward => {
            let mut v = children.to_vec();
            // From the top down, a selected layer swaps with the unselected one above it.
            for i in (0..v.len().saturating_sub(1)).rev() {
                if sel(&v[i]) && !sel(&v[i + 1]) {
                    v.swap(i, i + 1);
                }
            }
            v
        }
        ReorderKind::SendBackward => {
            let mut v = children.to_vec();
            for i in 1..v.len() {
                if sel(&v[i]) && !sel(&v[i - 1]) {
                    v.swap(i, i - 1);
                }
            }
            v
        }
    }
}

/// Layers that align/distribute may move: not locked, not placed by an auto
/// layout parent, and not inside another layer of the same request.
fn movable_layers(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    ids.iter()
        .copied()
        .filter(|id| {
            let Some(n) = doc.get(*id) else { return false };
            let in_flow = n.parent.and_then(|p| doc.get(p)).is_some_and(|p| p.props.layout_mode != fg_model::LayoutMode::None)
                && n.props.layout_positioning == fg_model::LayoutPositioning::Auto;
            !n.props.locked && !in_flow && !ids.iter().any(|o| o != id && doc.is_ancestor(*o, *id))
        })
        .collect()
}

/// Moves a layer by `d` in page coordinates (its parent may be rotated).
/// Returns whether it moved.
fn shift_on_page(tx: &mut Tx, id: NodeId, d: kurbo::Vec2) -> Result<bool, ApiError> {
    if d.hypot() < 1e-9 {
        return Ok(false);
    }
    let n = tx.doc.node(id)?;
    let parent_t = n.parent.map_or(kurbo::Affine::IDENTITY, |p| tx.doc.page_transform(p));
    let [a, b, c, dd, _, _] = parent_t.inverse().as_coeffs();
    let local = kurbo::Vec2::new(a * d.x + c * d.y, b * d.x + dd * d.y);
    let patch = PropsPatch { x: Some(round3(n.props.x + local.x)), y: Some(round3(n.props.y + local.y)), ..Default::default() };
    tx.apply(Op::Set { id, patch: Box::new(patch) })?;
    Ok(true)
}

/// x/y/rotation that give a layer the local transform `local` (translation
/// plus rotation about the box center, see `Node::local_transform`).
fn placement(p: &fg_model::Props, local: kurbo::Affine) -> PropsPatch {
    let [a, b, _, _, e, f] = local.as_coeffs();
    let theta = b.atan2(a);
    let c = kurbo::Vec2::new(p.width / 2.0, p.height / 2.0);
    let rc = kurbo::Affine::rotate(theta) * c.to_point();
    let (x, y) = (e - c.x + rc.x, f - c.y + rc.y);
    let mut rotation = round3(theta.to_degrees());
    if rotation <= -180.0 {
        rotation += 360.0;
    }
    let mut patch = PropsPatch { x: Some(round3(x)), y: Some(round3(y)), ..Default::default() };
    if (rotation - p.rotation).abs() > 1e-3 {
        patch.rotation = Some(rotation + 0.0);
    }
    patch
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn transform_paths(src: &[fg_model::VectorPath], parsed: &[kurbo::BezPath], t: kurbo::Affine) -> Vec<fg_model::VectorPath> {
    src.iter()
        .zip(parsed)
        .map(|(vp, path)| fg_model::VectorPath { data: fg_model::path_to_svg(&(t * path.clone())), winding_rule: vp.winding_rule })
        .collect()
}

/// Reads image bytes from a path or base64 data.
fn image_bytes(src: &ImageSource) -> Result<(Vec<u8>, Option<String>), ApiError> {
    use base64::Engine as _;
    match (&src.path, &src.data) {
        (Some(path), None) => {
            let bytes = std::fs::read(path).map_err(|e| ApiError::Invalid(format!("can't read image '{path}': {e}")))?;
            let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string());
            Ok((bytes, name))
        }
        (None, Some(data)) => {
            let b64 = data.split_once(";base64,").map_or(data.as_str(), |(_, d)| d);
            let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(clean)
                .map_err(|e| ApiError::Invalid(format!("invalid base64 image data: {e}")))?;
            Ok((bytes, None))
        }
        _ => Err(ApiError::Invalid("give exactly one of \"path\" or \"data\"".into())),
    }
}

pub(crate) fn run(tx: &mut Tx, cmd: Command) -> Result<Value, ApiError> {
    Ok(match cmd {
        Command::GetDocument(_) => {
            let pages: Vec<Value> = tx
                .doc
                .pages()
                .iter()
                .map(|p| {
                    let n = &tx.doc.get(*p).expect("page exists");
                    json!({"id": p.to_string(), "name": n.props.name, "top_level_layers": n.children.len()})
                })
                .collect();
            json!({
                "pages": pages,
                "current_page": tx.current_page.to_string(),
                "selection": tx.selection.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "node_count": tx.doc.len(),
                "version": tx.doc.version(),
            })
        }
        Command::GetTree(p) => {
            let root = match &p.root {
                Some(r) => tx.resolve(r)?,
                None => *tx.current_page,
            };
            match p.format.unwrap_or_default() {
                TreeFormat::Text => Value::String(tree::tree_text(tx.doc, root, p.depth)),
                TreeFormat::Json => tree::tree_json(tx.doc, root, p.depth),
            }
        }
        Command::GetNodes(p) => {
            let mut out = vec![];
            for r in &p.ids {
                let id = tx.resolve(r)?;
                out.push(tree::node_json(tx.doc, tx.doc.node(id)?));
            }
            Value::Array(out)
        }
        Command::FindNodes(p) => {
            let within = match &p.within {
                Some(r) => tx.resolve(r)?,
                None => *tx.current_page,
            };
            let name = p.name.map(|s| s.to_lowercase());
            let text = p.text.map(|s| s.to_lowercase());
            let limit = p.limit.unwrap_or(100);
            let mut out = vec![];
            for id in tx.doc.descendants(within).into_iter().skip(1) {
                let n = tx.doc.node(id)?;
                let ok = p.kind.is_none_or(|k| k == n.kind)
                    && name.as_ref().is_none_or(|s| n.props.name.to_lowercase().contains(s))
                    && text.as_ref().is_none_or(|s| n.kind == NodeKind::Text && n.props.characters.to_lowercase().contains(s));
                if ok {
                    out.push(json!({"id": id.to_string(), "type": n.kind.as_str(), "name": n.props.name,
                        "parent": n.parent.map(|p| p.to_string())}));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            Value::Array(out)
        }
        Command::CreateNodes(p) => {
            let parent = match &p.parent {
                Some(r) => tx.resolve(r)?,
                None => *tx.current_page,
            };
            let mut out = vec![];
            for (i, spec) in p.nodes.into_iter().enumerate() {
                let index = p.index.map_or(usize::MAX, |idx| idx + i);
                create(tx, spec, parent, index, &mut out)?;
            }
            json!({"created": out})
        }
        Command::UpdateNodes(p) => {
            let mut n = 0;
            for u in p.updates {
                let id = tx.resolve(&u.id)?;
                if u.props.is_empty() {
                    continue;
                }
                if u.props.component_source.is_some() || u.props.overridden.is_some() {
                    return Err(ApiError::Invalid("component_source and overridden are managed by Freegma".into()));
                }
                let mut patch = u.props;
                let node = tx.doc.node(id)?;
                crate::assets::validate_bindings(tx.doc, node.kind, &mut patch)?;
                crate::assets::detach_bindings(&node.props, &mut patch);
                // Like Figma: a uniform radius replaces per-corner ones.
                if patch.corner_radius.is_some() {
                    let np = &node.props;
                    for (set, cur) in [
                        (&mut patch.top_left_radius, np.top_left_radius),
                        (&mut patch.top_right_radius, np.top_right_radius),
                        (&mut patch.bottom_right_radius, np.bottom_right_radius),
                        (&mut patch.bottom_left_radius, np.bottom_left_radius),
                    ] {
                        if set.is_none() && cur.is_some() {
                            *set = Some(None);
                        }
                    }
                }
                if node.kind == NodeKind::Text {
                    text_patch(&node.props, &mut patch);
                }
                let is_inst_root = node.kind == NodeKind::Instance && enclosing_instance(tx.doc, id).is_none();
                if patch.component_id.is_some() && node.kind != NodeKind::Instance {
                    return Err(ApiError::Invalid("component_id can only be changed on an instance (to swap it)".into()));
                }
                if let Some(Some(c)) = patch.component_id
                    && tx.doc.get(c).is_none_or(|c| c.kind != NodeKind::Component)
                {
                    return Err(ApiError::Invalid(format!("{c} is not a COMPONENT")));
                }
                if node.kind == NodeKind::Instance || enclosing_instance(tx.doc, id).is_some() {
                    // Local edits inside instances become overrides.
                    let mut overridden = node.props.overridden.clone();
                    if let Value::Object(m) = serde_json::to_value(&patch).expect("serializable") {
                        for k in m.keys() {
                            let own = is_inst_root && (ROOT_OWN.contains(&k.as_str()) || k == "component_id");
                            if !own && !overridden.contains(k) {
                                overridden.push(k.clone());
                            }
                        }
                    }
                    if overridden != node.props.overridden {
                        patch.overridden = Some(overridden);
                    }
                }
                let old = (node.props.width, node.props.height);
                let resized = patch.width.is_some() || patch.height.is_some();
                tx.apply(Op::Set { id, patch: Box::new(patch) })?;
                fit_text(tx, id)?;
                if resized {
                    resize_children(tx, id, old, 0)?;
                }
                n += 1;
            }
            json!({"updated": n})
        }
        Command::DeleteNodes(p) => {
            let mut deleted = vec![];
            for r in &p.ids {
                let id = match tx.resolve(r) {
                    Ok(id) => id,
                    // Already removed together with an ancestor in this request.
                    Err(ApiError::Document(fg_model::DocumentError::NotFound(_))) => continue,
                    Err(e) => return Err(e),
                };
                if id == fg_model::NodeId::ROOT {
                    return Err(fg_model::DocumentError::Root.into());
                }
                if enclosing_instance(tx.doc, id).is_some() {
                    guard_structure(tx.doc, id, "delete")?;
                }
                tx.apply(Op::Remove { id })?;
                deleted.push(id.to_string());
            }
            if tx.doc.pages().is_empty() {
                return Err(ApiError::Invalid("a document needs at least one page".into()));
            }
            json!({"deleted": deleted})
        }
        Command::MoveNodes(p) => {
            let parent = tx.resolve(&p.parent)?;
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            guard_structure(tx.doc, parent, "move layers into")?;
            for id in &ids {
                if enclosing_instance(tx.doc, *id).is_some() {
                    guard_structure(tx.doc, *id, "move")?;
                }
            }
            let before: Vec<kurbo::Affine> = ids.iter().map(|id| tx.doc.page_transform(*id)).collect();
            // `index` counts the parent's other children: park the moved layers on
            // top first, then each one goes to its slot (the parked ones sit above
            // every slot, so taking them out doesn't shift it).
            for id in &ids {
                tx.apply(Op::Move { id: *id, parent, index: usize::MAX })?;
            }
            if let Some(idx) = p.index {
                for (i, id) in ids.iter().enumerate() {
                    tx.apply(Op::Move { id: *id, parent, index: idx + i })?;
                }
            }
            if p.keep_position {
                let parent_t = tx.doc.page_transform(parent);
                for (id, old) in ids.iter().zip(before) {
                    let n = tx.doc.node(*id)?;
                    let patch = placement(&n.props, parent_t.inverse() * old);
                    tx.apply(Op::Set { id: *id, patch: Box::new(patch) })?;
                }
            }
            json!({"moved": ids.len()})
        }
        Command::ReorderNodes(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            let mut parents: Vec<NodeId> = ids.iter().filter_map(|id| tx.doc.get(*id).and_then(|n| n.parent)).collect();
            parents.sort();
            parents.dedup();
            let mut moved = 0;
            for parent in parents {
                guard_structure(tx.doc, parent, "reorder layers in")?;
                let current = tx.doc.node(parent)?.children.clone();
                let target = restack(&current, &ids, p.order);
                // Fixing positions bottom-up: everything below `i` is already in place.
                for (i, id) in target.iter().enumerate() {
                    if tx.doc.node(parent)?.children.get(i) != Some(id) {
                        tx.apply(Op::Move { id: *id, parent, index: i })?;
                        moved += 1;
                    }
                }
            }
            json!({"moved": moved})
        }
        Command::AlignNodes(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            let movable = movable_layers(tx.doc, &ids);
            let target = match ids.as_slice() {
                // One layer: within its parent frame (nothing to align to on the page).
                [one] => {
                    let parent = tx.doc.node(*one)?.parent.ok_or(fg_model::DocumentError::Root)?;
                    if tx.doc.node(parent)?.kind == NodeKind::Page {
                        return Err(ApiError::Invalid("a single layer aligns within its parent frame; this one is on the page".into()));
                    }
                    tx.doc.page_bounds(parent)
                }
                _ => ids.iter().filter_map(|id| tx.doc.page_bounds(*id)).reduce(|a, b| a.union(b)),
            };
            let Some(t) = target else { return Ok(json!({"moved": 0})) };
            let mut moved = 0;
            for id in movable {
                let Some(b) = tx.doc.page_bounds(id) else { continue };
                let d = match p.align {
                    AlignKind::Left => kurbo::Vec2::new(t.x0 - b.x0, 0.0),
                    AlignKind::HorizontalCenter => kurbo::Vec2::new(t.center().x - b.center().x, 0.0),
                    AlignKind::Right => kurbo::Vec2::new(t.x1 - b.x1, 0.0),
                    AlignKind::Top => kurbo::Vec2::new(0.0, t.y0 - b.y0),
                    AlignKind::VerticalCenter => kurbo::Vec2::new(0.0, t.center().y - b.center().y),
                    AlignKind::Bottom => kurbo::Vec2::new(0.0, t.y1 - b.y1),
                };
                moved += usize::from(shift_on_page(tx, id, d)?);
            }
            json!({"moved": moved})
        }
        Command::DistributeNodes(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            let mut items: Vec<(NodeId, kurbo::Rect)> = movable_layers(tx.doc, &ids).into_iter().filter_map(|id| Some((id, tx.doc.page_bounds(id)?))).collect();
            let horizontal = p.axis == Axis::Horizontal;
            let lo = |r: &kurbo::Rect| if horizontal { (r.x0, r.width()) } else { (r.y0, r.height()) };
            items.sort_by(|a, b| lo(&a.1).0.total_cmp(&lo(&b.1).0));
            let gap = match p.spacing {
                Some(s) if items.len() >= 2 => s,
                None if items.len() >= 3 => {
                    let (first, last) = (&items[0].1, &items[items.len() - 1].1);
                    let span = if horizontal { last.x1 - first.x0 } else { last.y1 - first.y0 };
                    let sizes: f64 = items.iter().map(|(_, r)| lo(r).1).sum();
                    (span - sizes) / (items.len() - 1) as f64
                }
                _ => return Err(ApiError::Invalid("distribute needs 3 or more layers (or 2 with a spacing)".into())),
            };
            let mut pos = lo(&items[0].1).0;
            let mut moved = 0;
            for (id, r) in &items {
                let (start, len) = lo(r);
                let delta = pos - start;
                let d = if horizontal { kurbo::Vec2::new(delta, 0.0) } else { kurbo::Vec2::new(0.0, delta) };
                moved += usize::from(shift_on_page(tx, *id, d)?);
                pos += len + gap;
            }
            json!({"moved": moved, "spacing": round3(gap)})
        }
        Command::DuplicateNodes(p) => {
            let offset = (p.offset_x.unwrap_or(0.0), p.offset_y.unwrap_or(0.0));
            let mut out = vec![];
            for r in &p.ids {
                let src = tx.resolve(r)?;
                if enclosing_instance(tx.doc, src).is_some() {
                    guard_structure(tx.doc, src, "duplicate")?;
                }
                let n = tx.doc.node(src)?;
                let parent = n.parent.ok_or(fg_model::DocumentError::Root)?;
                if n.kind == NodeKind::Page {
                    // The copy goes right after the page and becomes the current one.
                    // Instances keep pointing at the original main components.
                    let index = tx.doc.pages().iter().position(|c| *c == src).expect("page listed") + 1;
                    let id = copy_subtree(tx, src, parent, index, (0.0, 0.0))?;
                    let name = format!("{} copy", tx.doc.node(src)?.props.name);
                    tx.apply(Op::Set { id, patch: Box::new(PropsPatch { name: Some(name), ..Default::default() }) })?;
                    *tx.current_page = id;
                    tx.selection.clear();
                    out.push(json!({"id": id.to_string(), "source": src.to_string()}));
                    continue;
                }
                let index = tx.doc.node(parent)?.children.iter().position(|c| *c == src).expect("child") + 1;
                let id = copy_subtree(tx, src, parent, index, offset)?;
                out.push(json!({"id": id.to_string(), "source": src.to_string()}));
            }
            json!({"duplicated": out})
        }
        Command::GroupNodes(p) => {
            let kind = match p.kind.unwrap_or_default() {
                GroupKind::Group => NodeKind::Group,
                GroupKind::Frame => NodeKind::Frame,
            };
            let id = wrap_nodes(tx, &p.ids, kind, p.name)?;
            json!({"id": id.to_string()})
        }
        Command::BooleanOperation(p) => {
            if p.ids.len() < 2 {
                return Err(ApiError::Invalid("a boolean operation needs at least two layers".into()));
            }
            let operation = p.operation.unwrap_or(fg_model::BooleanOperation::Union);
            let name = p.name.unwrap_or_else(|| operation.label().to_string());
            let id = wrap_nodes(tx, &p.ids, NodeKind::BooleanOperation, Some(name))?;
            // Like Figma, the result takes the bottom layer's paints.
            let bottom = tx.doc.node(id)?.children[0];
            let bp = tx.doc.node(bottom)?.props.clone();
            let patch = PropsPatch {
                boolean_operation: Some(operation),
                fills: Some(bp.fills),
                strokes: Some(bp.strokes),
                stroke_weight: Some(bp.stroke_weight),
                stroke_align: Some(bp.stroke_align),
                ..Default::default()
            };
            tx.apply(Op::Set { id, patch: Box::new(patch) })?;
            json!({"id": id.to_string()})
        }
        Command::FlattenNodes(p) => {
            let mut out = vec![];
            for r in &p.ids {
                let id = tx.resolve(r)?;
                flatten(tx, id)?;
                out.push(id.to_string());
            }
            json!({"flattened": out})
        }
        Command::UngroupNodes(p) => {
            let mut freed = vec![];
            for r in &p.ids {
                let g = tx.resolve(r)?;
                let n = tx.doc.node(g)?.clone();
                if !matches!(n.kind, NodeKind::Group | NodeKind::Frame | NodeKind::BooleanOperation) {
                    return Err(ApiError::Invalid(format!("{g} is a {}; only groups, frames and boolean operations can be ungrouped", n.kind)));
                }
                let parent = n.parent.ok_or(fg_model::DocumentError::Root)?;
                let index = tx.doc.node(parent)?.children.iter().position(|c| *c == g).expect("child");
                let t = n.local_transform();
                for (i, c) in n.children.iter().enumerate() {
                    let cn = tx.doc.node(*c)?.clone();
                    // New position: the child's box origin mapped through the group's transform.
                    let origin = t * kurbo::Point::new(cn.props.x, cn.props.y);
                    let rotation = cn.props.rotation + n.props.rotation;
                    tx.apply(Op::Move { id: *c, parent, index: index + i })?;
                    let mut patch = PropsPatch { x: Some(origin.x), y: Some(origin.y), ..Default::default() };
                    if n.props.rotation != 0.0 {
                        // Rotation is around the box center, so recompute the origin from it.
                        let center = (t * cn.local_transform()) * kurbo::Point::new(cn.props.width / 2.0, cn.props.height / 2.0);
                        patch.x = Some(center.x - cn.props.width / 2.0);
                        patch.y = Some(center.y - cn.props.height / 2.0);
                        patch.rotation = Some(rotation);
                    }
                    tx.apply(Op::Set { id: *c, patch: Box::new(patch) })?;
                    freed.push(c.to_string());
                }
                tx.apply(Op::Remove { id: g })?;
            }
            *tx.selection = freed.iter().filter_map(|s| s.parse().ok()).collect();
            json!({"ungrouped": freed})
        }
        Command::CreateComponent(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            let target = match ids.as_slice() {
                [id] if tx.doc.node(*id)?.kind == NodeKind::Frame => *id,
                [] => return Err(ApiError::Invalid("nothing to turn into a component".into())),
                _ => {
                    let r = run(tx, Command::GroupNodes(GroupNodesParams { ids: p.ids.clone(), kind: Some(GroupKind::Frame), name: None }))?;
                    r["id"].as_str().and_then(|s| s.parse().ok()).expect("group id")
                }
            };
            if let Some(i) = enclosing_instance(tx.doc, target) {
                return Err(ApiError::Invalid(format!("{target} is inside instance {i}; detach it first")));
            }
            tx.apply(Op::SetKind { id: target, kind: NodeKind::Component })?;
            let mut patch = PropsPatch::default();
            if let Some(name) = p.name {
                patch.name = Some(name);
            } else if tx.doc.node(target)?.props.name == "Frame" {
                patch.name = Some("Component".into());
            }
            if !patch.is_empty() {
                tx.apply(Op::Set { id: target, patch: Box::new(patch) })?;
            }
            *tx.selection = vec![target];
            json!({"id": target.to_string()})
        }
        Command::CreateInstance(p) => {
            let comp = tx.resolve(&p.component)?;
            let parent = match &p.parent {
                Some(r) => tx.resolve(r)?,
                None => *tx.current_page,
            };
            guard_structure(tx.doc, parent, "add layers to")?;
            let comp = resolve_variant(tx.doc, comp, p.variant.as_ref())?;
            let id = instantiate(tx, comp, parent, p.index.unwrap_or(usize::MAX))?;
            if p.x.is_some() || p.y.is_some() {
                tx.apply(Op::Set { id, patch: Box::new(PropsPatch { x: p.x, y: p.y, ..Default::default() }) })?;
            }
            if let Some(r) = &p.reference {
                tx.refs.insert(r.trim_start_matches('$').to_string(), id);
            }
            if let Some(props) = p.properties {
                run(tx, Command::SetComponentProperties(SetComponentPropertiesParams { ids: vec![id.to_string()], properties: props }))?;
            }
            json!({"id": id.to_string(), "tree": tree::tree_text(tx.doc, id, None)})
        }
        Command::DetachInstance(p) => {
            let mut out = vec![];
            for r in &p.ids {
                let id = tx.resolve(r)?;
                if tx.doc.node(id)?.kind != NodeKind::Instance {
                    return Err(ApiError::Invalid(format!("{id} is not an instance")));
                }
                if enclosing_instance(tx.doc, id).is_some() {
                    guard_structure(tx.doc, id, "detach")?;
                }
                tx.apply(Op::SetKind { id, kind: NodeKind::Frame })?;
                tx.apply(Op::Set { id, patch: Box::new(PropsPatch { component_id: Some(None), overridden: Some(vec![]), ..Default::default() }) })?;
                // Mirrored layers become ordinary layers; nested instances stay
                // instances of their own component and resync from it.
                let mut stack: Vec<NodeId> = tx.doc.node(id)?.children.clone();
                while let Some(c) = stack.pop() {
                    let cn = tx.doc.node(c)?.clone();
                    tx.apply(Op::Set { id: c, patch: Box::new(PropsPatch { component_source: Some(None), overridden: Some(vec![]), ..Default::default() }) })?;
                    if cn.kind != NodeKind::Instance {
                        stack.extend(cn.children);
                    } else {
                        for g in tx.doc.descendants(c).into_iter().skip(1) {
                            let inv = tx.doc.apply(&Op::Remove { id: g }).ok();
                            if let Some(inv) = inv {
                                tx.revert.push(inv);
                            }
                        }
                    }
                }
                out.push(id.to_string());
            }
            json!({"detached": out})
        }
        Command::CombineAsVariants(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            if ids.is_empty() {
                return Err(ApiError::Invalid("nothing to combine".into()));
            }
            for id in &ids {
                if tx.doc.node(*id)?.kind != NodeKind::Component {
                    return Err(ApiError::Invalid(format!("{id} is not a COMPONENT; create_component first")));
                }
            }
            // Name variants that don't follow "prop=value" yet.
            let mut used = std::collections::HashSet::new();
            for (i, id) in ids.iter().enumerate() {
                let name = tx.doc.node(*id)?.props.name.clone();
                let props = crate::variants::parse(&name);
                let mut new_name = match props {
                    Some(p) => crate::variants::format(&p),
                    None => format!("variant={}", if name.trim().is_empty() { format!("Variant {}", i + 1) } else { name.clone() }),
                };
                while !used.insert(new_name.clone()) {
                    new_name = format!("variant=Variant {}", i + 1);
                }
                if new_name != name {
                    tx.apply(Op::Set { id: *id, patch: Box::new(PropsPatch { name: Some(new_name), ..Default::default() }) })?;
                }
            }
            let r = run(tx, Command::GroupNodes(GroupNodesParams { ids: p.ids.clone(), kind: Some(GroupKind::Frame), name: None }))?;
            let set: NodeId = r["id"].as_str().and_then(|s| s.parse().ok()).expect("group id");
            tx.apply(Op::SetKind { id: set, kind: NodeKind::ComponentSet })?;
            // Some breathing room around the variants.
            let sp = tx.doc.node(set)?.props.clone();
            let pad = 20.0;
            tx.apply(Op::Set { id: set, patch: Box::new(PropsPatch {
                x: Some(sp.x - pad), y: Some(sp.y - pad), width: Some(sp.width + 2.0 * pad), height: Some(sp.height + 2.0 * pad),
                name: Some(p.name.unwrap_or_else(|| tx.doc.get(ids[0]).map(|_| "Component set".to_string()).unwrap_or_default())),
                fills: Some(vec![]),
                ..Default::default()
            }) })?;
            for c in tx.doc.node(set)?.children.clone() {
                let cp = tx.doc.node(c)?.props.clone();
                tx.apply(Op::Set { id: c, patch: Box::new(PropsPatch { x: Some(cp.x + pad), y: Some(cp.y + pad), ..Default::default() }) })?;
            }
            *tx.selection = vec![set];
            json!({"id": set.to_string(), "options": crate::variants::options(tx.doc, set)})
        }
        Command::SetVariant(p) => {
            let mut out = vec![];
            for r in &p.ids {
                let id = tx.resolve(r)?;
                let n = tx.doc.node(id)?;
                if n.kind != NodeKind::Instance {
                    return Err(ApiError::Invalid(format!("{id} is not an instance")));
                }
                let comp = n.props.component_id.ok_or_else(|| ApiError::Invalid(format!("{id} has no component")))?;
                let set = crate::variants::set_of(tx.doc, comp).ok_or_else(|| ApiError::Invalid(format!("{id}'s component {comp} is not a variant (not inside a COMPONENT_SET)")))?;
                let opts = crate::variants::options(tx.doc, set);
                for (k, v) in &p.properties {
                    match opts.get(k) {
                        None => return Err(ApiError::Invalid(format!("unknown variant property '{k}'; available: {}", opts.keys().cloned().collect::<Vec<_>>().join(", ")))),
                        Some(vals) if !vals.contains(v) => return Err(ApiError::Invalid(format!("'{k}' has no value '{v}'; available: {}", vals.join(", ")))),
                        _ => {}
                    }
                }
                let mut wanted = crate::variants::parse(&tx.doc.node(comp)?.props.name).unwrap_or_default();
                wanted.extend(p.properties.clone());
                let changed: Vec<String> = p.properties.keys().cloned().collect();
                let target = crate::variants::find(tx.doc, set, &wanted, &changed)
                    .ok_or_else(|| ApiError::Invalid(format!("no variant has {}", crate::variants::format(&p.properties))))?;
                if target != comp {
                    tx.apply(Op::Set { id, patch: Box::new(PropsPatch { component_id: Some(Some(target)), ..Default::default() }) })?;
                }
                out.push(json!({"id": id.to_string(), "component_id": target.to_string(), "variant": tx.doc.node(target)?.props.name}));
            }
            json!({"updated": out})
        }
        Command::AddComponentProperty(p) => {
            use fg_model::ComponentPropertyKind as K;
            let owner = tx.resolve(&p.component)?;
            let o = tx.doc.node(owner)?.clone();
            let probe = match o.kind {
                NodeKind::Component => owner,
                NodeKind::ComponentSet => *o.children.first().ok_or_else(|| ApiError::Invalid("empty component set".into()))?,
                k => return Err(ApiError::Invalid(format!("{owner} is a {k}; properties go on a COMPONENT or COMPONENT_SET"))),
            };
            if crate::variants::set_of(tx.doc, owner).is_some() {
                return Err(ApiError::Invalid(format!("{owner} is a variant; add properties to its COMPONENT_SET")));
            }
            let layer = find_layer(tx.doc, probe, &p.layer).ok_or_else(|| ApiError::Invalid(format!("no layer named '{}' in {probe}", p.layer)))?;
            let lk = tx.doc.node(layer)?.kind;
            match p.kind {
                K::Text if lk != NodeKind::Text => return Err(ApiError::Invalid(format!("'{}' is a {lk}; TEXT properties need a TEXT layer", p.layer))),
                K::InstanceSwap if lk != NodeKind::Instance => return Err(ApiError::Invalid(format!("'{}' is a {lk}; INSTANCE_SWAP properties need a nested INSTANCE", p.layer))),
                _ => {}
            }
            let mut defs = o.props.component_properties.clone();
            if defs.iter().any(|d| d.name == p.name) {
                return Err(ApiError::Invalid(format!("property '{}' already exists", p.name)));
            }
            defs.push(fg_model::ComponentProperty { name: p.name.clone(), kind: p.kind, layer: p.layer.clone() });
            tx.apply(Op::Set { id: owner, patch: Box::new(PropsPatch { component_properties: Some(defs), ..Default::default() }) })?;
            json!({"added": p.name})
        }
        Command::RemoveComponentProperty(p) => {
            let owner = tx.resolve(&p.component)?;
            let mut defs = tx.doc.node(owner)?.props.component_properties.clone();
            let before = defs.len();
            defs.retain(|d| d.name != p.name);
            if defs.len() == before {
                return Err(ApiError::Invalid(format!("no property named '{}'", p.name)));
            }
            tx.apply(Op::Set { id: owner, patch: Box::new(PropsPatch { component_properties: Some(defs), ..Default::default() }) })?;
            json!({"removed": p.name})
        }
        Command::SetComponentProperties(p) => {
            use fg_model::ComponentPropertyKind as K;
            let mut updates = vec![];
            for r in &p.ids {
                let inst = tx.resolve(r)?;
                if tx.doc.node(inst)?.kind != NodeKind::Instance {
                    return Err(ApiError::Invalid(format!("{inst} is not an instance")));
                }
                let defs = instance_property_defs(tx.doc, inst);
                for (name, value) in &p.properties {
                    let Some(def) = defs.iter().find(|d| &d.name == name) else {
                        let names: Vec<_> = defs.iter().map(|d| d.name.clone()).collect();
                        return Err(ApiError::Invalid(format!("{inst} has no property '{name}'; available: {}", if names.is_empty() { "none".into() } else { names.join(", ") })));
                    };
                    let layer = find_layer(tx.doc, inst, &def.layer).ok_or_else(|| ApiError::Invalid(format!("layer '{}' not found in {inst}", def.layer)))?;
                    let mut u = json!({"id": layer.to_string()});
                    match (def.kind, value) {
                        (K::Text, Value::String(s)) => u["characters"] = s.clone().into(),
                        (K::Boolean, Value::Bool(b)) => u["visible"] = (*b).into(),
                        (K::InstanceSwap, Value::String(s)) => u["component_id"] = tx.resolve(s)?.to_string().into(),
                        (k, v) => return Err(ApiError::Invalid(format!("'{name}' is a {k:?} property; got {v}"))),
                    }
                    updates.push(serde_json::from_value::<UpdateSpec>(u).expect("valid update"));
                }
            }
            run(tx, Command::UpdateNodes(UpdateNodesParams { updates }))?
        }
        Command::ResetOverrides(p) => {
            let mut n = 0;
            for r in &p.ids {
                let id = tx.resolve(r)?;
                for d in tx.doc.descendants(id) {
                    if !tx.doc.node(d)?.props.overridden.is_empty() {
                        tx.apply(Op::Set { id: d, patch: Box::new(PropsPatch { overridden: Some(vec![]), ..Default::default() }) })?;
                        n += 1;
                    }
                }
            }
            json!({"reset": n})
        }
        Command::CreatePage(p) => {
            let id = tx.doc.alloc_id();
            let mut props = NodeKind::Page.default_props();
            props.name = p.name;
            tx.apply(Op::Insert { id, kind: NodeKind::Page, parent: NodeId::ROOT, index: usize::MAX, props: Box::new(props) })?;
            *tx.current_page = id;
            tx.selection.clear();
            json!({"id": id.to_string()})
        }
        Command::AddImage(p) => {
            let (bytes, _) = image_bytes(&p.source)?;
            let hash = tx.doc.add_image(bytes)?;
            let img = tx.doc.image(&hash).expect("just added");
            json!({"image_hash": hash, "width": img.width, "height": img.height})
        }
        Command::CreateImage(p) => {
            let (bytes, file_name) = image_bytes(&p.source)?;
            let hash = tx.doc.add_image(bytes)?;
            let img = tx.doc.image(&hash).expect("just added");
            let (iw, ih) = (img.width as f64, img.height as f64);
            let (width, height) = match (p.width, p.height) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w * ih / iw),
                (None, Some(h)) => (h * iw / ih, h),
                (None, None) => (iw, ih),
            };
            if !(width > 0.0 && height > 0.0) {
                return Err(ApiError::Invalid("width and height must be positive".into()));
            }
            let parent = match &p.parent {
                Some(r) => tx.resolve(r)?,
                None => *tx.current_page,
            };
            let mut paint = fg_model::ImagePaint::new(hash.clone());
            paint.scale_mode = p.scale_mode.unwrap_or_default();
            let spec = NodeSpec {
                kind: NodeKind::Rectangle,
                reference: None,
                props: PropsPatch {
                    name: Some(p.name.or(file_name).unwrap_or_else(|| "Image".into())),
                    x: Some(p.x.unwrap_or(0.0)),
                    y: Some(p.y.unwrap_or(0.0)),
                    width: Some(width),
                    height: Some(height),
                    fills: Some(vec![fg_model::Paint::Image(paint)]),
                    ..Default::default()
                },
                children: vec![],
            };
            let mut out = vec![];
            let id = create(tx, spec, parent, p.index.unwrap_or(usize::MAX), &mut out)?;
            json!({"id": id.to_string(), "image_hash": hash, "width": width, "height": height})
        }
        Command::ImportSvg(p) => crate::io::import_svg(tx, p)?,
        Command::ExportNodes(p) => crate::io::export_nodes(tx, p)?,
        Command::GetCss(p) => crate::io::get_css(tx, p)?,
        Command::SetCurrentPage(p) => {
            let id = tx.resolve(&p.page)?;
            if tx.doc.node(id)?.kind != NodeKind::Page {
                return Err(ApiError::Invalid(format!("{id} is not a page")));
            }
            *tx.current_page = id;
            tx.selection.clear();
            json!({"current_page": id.to_string()})
        }
        Command::GetSelection(_) => {
            let nodes: Vec<Value> = tx.selection.iter().filter_map(|id| tx.doc.get(*id)).map(|n| tree::node_json(tx.doc, n)).collect();
            Value::Array(nodes)
        }
        Command::SetTextStyle(p) => {
            if p.style.is_empty() {
                return Err(ApiError::Invalid("style is empty; set at least one of font_family, font_size, font_weight, italic, letter_spacing, text_decoration, text_case, fills".into()));
            }
            let mut updates = vec![];
            for r in &p.ids {
                let id = tx.resolve(r)?;
                let n = tx.doc.node(id)?;
                if n.kind != NodeKind::Text {
                    return Err(ApiError::Invalid(format!("{id} is a {}, not a TEXT layer", n.kind)));
                }
                let len = n.props.characters.chars().count();
                let start = p.start.unwrap_or(0).min(len);
                let end = p.end.unwrap_or(len).min(len);
                if start > end {
                    return Err(ApiError::Invalid(format!("start ({start}) is after end ({end})")));
                }
                let mut u = serde_json::Map::new();
                u.insert("id".into(), id.to_string().into());
                if start == 0 && end == len {
                    // Whole text: the layer's own properties, without range overrides.
                    if let Value::Object(m) = serde_json::to_value(&p.style).expect("serializable") {
                        u.extend(m);
                    }
                    let ranges: Vec<fg_model::TextStyleRange> = n
                        .props
                        .text_style_ranges
                        .iter()
                        .map(|r| fg_model::TextStyleRange { start: r.start, end: r.end, style: r.style.clone().without(&p.style) })
                        .collect();
                    u.insert("text_style_ranges".into(), serde_json::to_value(ranges).expect("serializable"));
                } else {
                    let ranges = fg_model::text_style::set_range_style(&n.props, start, end, &p.style);
                    u.insert("text_style_ranges".into(), serde_json::to_value(ranges).expect("serializable"));
                }
                updates.push(serde_json::from_value(Value::Object(u)).map_err(|e| ApiError::Invalid(e.to_string()))?);
            }
            let count = updates.len();
            run(tx, Command::UpdateNodes(UpdateNodesParams { updates }))?;
            json!({"updated": count})
        }
        Command::ListVariables(_) => crate::assets::list_variables(tx.doc),
        Command::ListStyles(_) => crate::assets::list_styles(tx.doc),
        Command::SetVariableCollection(p) => crate::assets::set_variable_collection(tx, p)?,
        Command::SetVariables(p) => crate::assets::set_variables(tx, p)?,
        Command::SetStyles(p) => crate::assets::set_styles(tx, p)?,
        Command::DeleteAssets(p) => crate::assets::delete_assets(tx, p)?,
        Command::BindVariable(p) => crate::assets::bind_variable(tx, p)?,
        Command::ListFonts(p) => {
            let q = p.query.as_deref().unwrap_or("").to_lowercase();
            let fonts: Vec<&fg_render::text::FontFamily> = fg_render::text::list_fonts().iter().filter(|f| f.family.to_lowercase().contains(&q)).collect();
            json!({"count": fonts.len(), "fonts": fonts})
        }
        Command::SetSelection(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            if let Some(page) = ids.first().and_then(|id| tx.doc.page_of(*id)) {
                *tx.current_page = page;
            }
            *tx.selection = ids;
            json!({"selected": tx.selection.len()})
        }
        Command::Batch(b) => {
            let mut results = vec![];
            for c in b.commands {
                if matches!(c, Command::Undo(_) | Command::Redo(_) | Command::Render(_) | Command::Save(_) | Command::OpenFile(_)) {
                    return Err(ApiError::Invalid(format!("{} can't be used inside a batch", c.name())));
                }
                let name = c.name();
                results.push(run(tx, c).map_err(|e| ApiError::Invalid(format!("{name}: {e}")))?);
            }
            json!({"results": results})
        }
        Command::Undo(_) | Command::Redo(_) | Command::Render(_) | Command::Save(_) | Command::OpenFile(_) => unreachable!("handled by Engine::execute"),
    })
}
