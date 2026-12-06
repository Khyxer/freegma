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
struct Tx<'a> {
    doc: &'a mut Document,
    current_page: &'a mut NodeId,
    selection: &'a mut Vec<NodeId>,
    /// Inverse ops per applied op, in application order (reverted backwards).
    revert: Vec<Vec<Op>>,
    refs: HashMap<String, NodeId>,
    touched: Vec<NodeId>,
}

impl Tx<'_> {
    fn apply(&mut self, op: Op) -> Result<(), ApiError> {
        // Removed/moved nodes leave their old parent: it changed too (e.g. a group to refit).
        if let Op::Remove { id } | Op::Move { id, .. } = &op
            && let Some(parent) = self.doc.get(*id).and_then(|n| n.parent)
        {
            self.touched.push(parent);
        }
        let inverse = self.doc.apply(&op)?;
        self.touched.push(op.target());
        self.revert.push(inverse);
        Ok(())
    }

    fn resolve(&self, r: &str) -> Result<NodeId, ApiError> {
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
        };
        let result = run(&mut tx, cmd).and_then(|v| {
            if mutation {
                refit_groups(&mut tx)?;
                relayout(&mut tx)?;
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

fn fit_text(tx: &mut Tx, id: NodeId) -> Result<(), ApiError> {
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
    if !spec.children.is_empty() && !matches!(spec.kind, NodeKind::Frame | NodeKind::Group) {
        return Err(ApiError::Invalid(format!("{} nodes can't have children; use a FRAME or GROUP", spec.kind)));
    }
    let id = tx.doc.alloc_id();
    let mut props = spec.kind.default_props();
    props.apply(&spec.props);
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

/// Copies a subtree as new nodes under `parent` at `index`; returns the new root id.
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
            if n.kind == NodeKind::Group && !groups.contains(&c) {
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
        let union = n
            .children
            .iter()
            .filter_map(|c| tx.doc.get(*c))
            .map(bounds_in_parent)
            .reduce(|a, b| a.union(b))
            .expect("non-empty");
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

// ---- Auto layout --------------------------------------------------------------
//
// Auto layout frames position (and optionally size) their children. Results
// are written as ordinary x/y/width/height changes inside the same
// transaction, so they're undoable, visible to agents and need no special
// handling in the renderer.

use fg_model::{CounterAlign, LayoutMode, LayoutPositioning, LayoutSizing, PrimaryAlign};

fn is_auto_layout(doc: &Document, id: NodeId) -> bool {
    doc.get(id).is_some_and(|n| n.kind == NodeKind::Frame && n.props.layout_mode != LayoutMode::None)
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

/// Positions the children of one auto layout frame and applies HUG/FILL.
/// Returns the children whose size changed (they need their own pass).
fn layout_frame(tx: &mut Tx, id: NodeId) -> Result<Vec<NodeId>, ApiError> {
    let f = tx.doc.node(id)?.clone();
    let p = &f.props;
    let horizontal = p.layout_mode == LayoutMode::Horizontal;
    let flow: Vec<NodeId> = f
        .children
        .iter()
        .copied()
        .filter(|c| tx.doc.get(*c).is_some_and(|n| n.props.visible && n.props.layout_positioning == LayoutPositioning::Auto))
        .collect();
    // (main, cross) helpers.
    let mc = |w: f64, h: f64| if horizontal { (w, h) } else { (h, w) };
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
    let n = flow.len();
    let gaps = p.item_spacing * n.saturating_sub(1) as f64;

    // Frame size (HUG) from children.
    let (mut fw_main, mut fw_cross) = mc(p.width, p.height);
    let sizes: Vec<(f64, f64)> = flow.iter().map(|c| {
        let cn = tx.doc.get(*c).expect("flow child");
        mc(cn.props.width, cn.props.height)
    }).collect();
    if sizing_main == LayoutSizing::Hug {
        fw_main = pad_main0 + pad_main1 + gaps + sizes.iter().map(|s| s.0).sum::<f64>();
    }
    if sizing_cross == LayoutSizing::Hug {
        fw_cross = pad_cross0 + pad_cross1 + sizes.iter().map(|s| s.1).fold(0.0, f64::max);
    }
    let inner_main = (fw_main - pad_main0 - pad_main1).max(0.0);
    let inner_cross = (fw_cross - pad_cross0 - pad_cross1).max(0.0);

    // FILL children share the free space along the main axis.
    let fills: Vec<bool> = flow.iter().map(|c| sizing_main != LayoutSizing::Hug && child_sizing(tx.doc.get(*c).expect("child")).0 == LayoutSizing::Fill).collect();
    let fixed_total: f64 = sizes.iter().zip(&fills).filter(|(_, f)| !**f).map(|(s, _)| s.0).sum();
    let fill_count = fills.iter().filter(|f| **f).count();
    let fill_size = if fill_count > 0 { ((inner_main - gaps - fixed_total) / fill_count as f64).max(0.0) } else { 0.0 };

    let mut mains: Vec<f64> = sizes.iter().zip(&fills).map(|(s, f)| if *f { fill_size } else { s.0 }).collect();
    let crosses: Vec<f64> = flow
        .iter()
        .zip(&sizes)
        .map(|(c, s)| {
            let fill_cross = sizing_cross != LayoutSizing::Hug && child_sizing(tx.doc.get(*c).expect("child")).1 == LayoutSizing::Fill;
            if fill_cross { inner_cross } else { s.1 }
        })
        .collect();

    // Text whose width is set by the layout re-wraps; measure its new height.
    let mut refills = vec![];
    for (i, c) in flow.iter().enumerate() {
        let cn = tx.doc.get(*c).expect("child").clone();
        let (cw, ch) = if horizontal { (mains[i], crosses[i]) } else { (crosses[i], mains[i]) };
        let width_driven = (cw - cn.props.width).abs() > 0.001;
        if cn.kind == fg_model::NodeKind::Text && width_driven {
            let mut props = cn.props.clone();
            props.width = cw;
            if props.text_auto_resize == fg_model::TextAutoResize::WidthAndHeight {
                props.text_auto_resize = fg_model::TextAutoResize::Height;
                let inv = tx.doc.apply(&Op::Set { id: *c, patch: Box::new(PropsPatch { text_auto_resize: Some(props.text_auto_resize), ..Default::default() }) })?;
                tx.revert.push(inv);
            }
            let (_, h) = fg_render::text::measure(&props);
            let cross_fill = child_sizing(&cn).1 == LayoutSizing::Fill;
            let new_h = if horizontal && cross_fill { ch } else { h };
            if !horizontal {
                mains[i] = h;
            }
            set_box(tx, *c, None, None, Some(cw), Some(new_h))?;
        } else if width_driven || (ch - cn.props.height).abs() > 0.001 {
            set_box(tx, *c, None, None, Some(cw), Some(ch))?;
            refills.push(*c);
        }
    }
    // Recompute hug size if text heights changed it.
    if sizing_main == LayoutSizing::Hug {
        fw_main = pad_main0 + pad_main1 + gaps + mains.iter().sum::<f64>();
    }

    // Distribute along the main axis.
    let total: f64 = mains.iter().sum::<f64>() + gaps;
    let (mut cursor, gap) = match p.primary_axis_align_items {
        PrimaryAlign::Min => (pad_main0, p.item_spacing),
        PrimaryAlign::Center => (pad_main0 + (inner_main - total) / 2.0, p.item_spacing),
        PrimaryAlign::Max => (pad_main0 + inner_main - total, p.item_spacing),
        PrimaryAlign::SpaceBetween if n > 1 => (pad_main0, (inner_main - mains.iter().sum::<f64>()) / (n - 1) as f64),
        PrimaryAlign::SpaceBetween => (pad_main0, 0.0),
    };
    for (i, c) in flow.iter().enumerate() {
        let cross_size = {
            let cn = tx.doc.get(*c).expect("child");
            mc(cn.props.width, cn.props.height).1
        };
        let cross = match p.counter_axis_align_items {
            CounterAlign::Min => pad_cross0,
            CounterAlign::Center => pad_cross0 + (inner_cross - cross_size) / 2.0,
            CounterAlign::Max => pad_cross0 + inner_cross - cross_size,
        };
        let (x, y) = if horizontal { (cursor, cross) } else { (cross, cursor) };
        set_box(tx, *c, Some(x), Some(y), None, None)?;
        cursor += mains[i] + gap;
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

fn run(tx: &mut Tx, cmd: Command) -> Result<Value, ApiError> {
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
                tx.apply(Op::Set { id, patch: Box::new(u.props) })?;
                fit_text(tx, id)?;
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
                tx.apply(Op::Remove { id })?;
                deleted.push(id.to_string());
            }
            json!({"deleted": deleted})
        }
        Command::MoveNodes(p) => {
            let parent = tx.resolve(&p.parent)?;
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            for (i, id) in ids.iter().enumerate() {
                let index = p.index.map_or(usize::MAX, |idx| idx + i);
                tx.apply(Op::Move { id: *id, parent, index })?;
            }
            json!({"moved": ids.len()})
        }
        Command::DuplicateNodes(p) => {
            let offset = (p.offset_x.unwrap_or(0.0), p.offset_y.unwrap_or(0.0));
            let mut out = vec![];
            for r in &p.ids {
                let src = tx.resolve(r)?;
                let n = tx.doc.node(src)?;
                let parent = n.parent.ok_or(fg_model::DocumentError::Root)?;
                if n.kind == NodeKind::Page {
                    return Err(ApiError::Invalid("pages can't be duplicated yet".into()));
                }
                let index = tx.doc.node(parent)?.children.iter().position(|c| *c == src).expect("child") + 1;
                let id = copy_subtree(tx, src, parent, index, offset)?;
                out.push(json!({"id": id.to_string(), "source": src.to_string()}));
            }
            json!({"duplicated": out})
        }
        Command::GroupNodes(p) => {
            let ids = p.ids.iter().map(|r| tx.resolve(r)).collect::<Result<Vec<_>, _>>()?;
            let Some(first) = ids.first() else { return Err(ApiError::Invalid("nothing to group".into())) };
            let parent = tx.doc.node(*first)?.parent.ok_or(fg_model::DocumentError::Root)?;
            if ids.iter().any(|id| tx.doc.get(*id).and_then(|n| n.parent) != Some(parent)) {
                return Err(ApiError::Invalid("all nodes must have the same parent to be grouped".into()));
            }
            let siblings = tx.doc.node(parent)?.children.clone();
            // Keep stacking order; the group takes the top-most member's place.
            let mut ordered: Vec<NodeId> = siblings.iter().copied().filter(|c| ids.contains(c)).collect();
            let index = siblings.iter().position(|c| Some(c) == ordered.last()).expect("member") + 1 - ordered.len();
            let union = ordered.iter().filter_map(|id| tx.doc.get(*id)).map(bounds_in_parent).reduce(|a, b| a.union(b)).expect("non-empty");
            let kind = match p.kind.unwrap_or_default() {
                GroupKind::Group => NodeKind::Group,
                GroupKind::Frame => NodeKind::Frame,
            };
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
            if let Some(name) = p.name {
                props.name = name;
            }
            tx.apply(Op::Insert { id, kind, parent, index, props: Box::new(props) })?;
            for c in ordered.drain(..) {
                let cp = tx.doc.node(c)?.props.clone();
                tx.apply(Op::Move { id: c, parent: id, index: usize::MAX })?;
                tx.apply(Op::Set { id: c, patch: Box::new(PropsPatch { x: Some(cp.x - union.x0), y: Some(cp.y - union.y0), ..Default::default() }) })?;
            }
            *tx.selection = vec![id];
            json!({"id": id.to_string()})
        }
        Command::UngroupNodes(p) => {
            let mut freed = vec![];
            for r in &p.ids {
                let g = tx.resolve(r)?;
                let n = tx.doc.node(g)?.clone();
                if !matches!(n.kind, NodeKind::Group | NodeKind::Frame) {
                    return Err(ApiError::Invalid(format!("{g} is a {}; only groups and frames can be ungrouped", n.kind)));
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
        Command::CreatePage(p) => {
            let id = tx.doc.alloc_id();
            let mut props = NodeKind::Page.default_props();
            props.name = p.name;
            tx.apply(Op::Insert { id, kind: NodeKind::Page, parent: NodeId::ROOT, index: usize::MAX, props: Box::new(props) })?;
            *tx.current_page = id;
            tx.selection.clear();
            json!({"id": id.to_string()})
        }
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
                if matches!(c, Command::Undo(_) | Command::Redo(_) | Command::Render(_)) {
                    return Err(ApiError::Invalid(format!("{} can't be used inside a batch", c.name())));
                }
                let name = c.name();
                results.push(run(tx, c).map_err(|e| ApiError::Invalid(format!("{name}: {e}")))?);
            }
            json!({"results": results})
        }
        Command::Undo(_) | Command::Redo(_) | Command::Render(_) => unreachable!("handled by Engine::execute"),
    })
}
