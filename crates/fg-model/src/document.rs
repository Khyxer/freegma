use crate::{NodeId, NodeKind, Op, Props, PropsPatch};
use kurbo::{Affine, Point, Rect};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
// Persistent collections: cloning a Document is O(1), so render threads and
// agents can take cheap snapshots while the user keeps editing.
use imbl::{HashMap, Vector as VecDeque};

/// How many recent node changes the document remembers for incremental
/// consumers (e.g. the canvas tile cache).
const CHANGE_LOG_LEN: usize = 8192;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    /// Bottom to top.
    pub children: Vec<NodeId>,
    pub props: Props,
}

impl Node {
    /// Transform from this node's local space to its parent's space.
    pub fn local_transform(&self) -> Affine {
        let p = &self.props;
        let mut t = Affine::translate((p.x, p.y));
        if p.rotation != 0.0 {
            let c = Point::new(p.width / 2.0, p.height / 2.0);
            t *= Affine::rotate_about(p.rotation.to_radians(), c);
        }
        t
    }

    pub fn local_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.props.width, self.props.height)
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DocumentError {
    #[error("node {0} not found")]
    NotFound(NodeId),
    #[error("node {0} already exists")]
    DuplicateId(NodeId),
    #[error("{child} ({child_kind}) can't be placed inside {parent} ({parent_kind})")]
    InvalidParent { child: NodeId, child_kind: NodeKind, parent: NodeId, parent_kind: NodeKind },
    #[error("can't move {0} inside itself or one of its descendants")]
    Cycle(NodeId),
    #[error("the document root can't be removed or moved")]
    Root,
    #[error("a document must keep at least one page")]
    LastPage,
    #[error("invalid document file: {0}")]
    Format(String),
    #[error("invalid image: {0}")]
    Image(String),
}

/// The document tree. All mutation goes through [`Document::apply`].
/// Cloning is O(1) (structural sharing).
#[derive(Clone, Debug)]
pub struct Document {
    nodes: HashMap<NodeId, Node>,
    client: u32,
    next_seq: u32,
    version: u64,
    /// (version after the change, node changed). Removed nodes are listed
    /// with their whole subtree.
    change_log: VecDeque<(u64, NodeId)>,
    /// Images by hash. Never removed while editing (undo may bring back a
    /// layer that uses one); unused images are dropped when saving.
    images: HashMap<String, crate::ImageAsset>,
    /// Styles and variables by id (same id space as nodes).
    assets: HashMap<NodeId, crate::Asset>,
}

impl Document {
    /// New document with one empty page. `client` is the id namespace of
    /// this editing session.
    pub fn new(client: u32) -> Self {
        let mut doc = Self { nodes: HashMap::new(), client, next_seq: 1, version: 0, change_log: VecDeque::new(), images: HashMap::new(), assets: HashMap::new() };
        doc.nodes.insert(
            NodeId::ROOT,
            Node {
                id: NodeId::ROOT,
                kind: NodeKind::Document,
                parent: None,
                children: vec![],
                props: NodeKind::Document.default_props(),
            },
        );
        let page = doc.alloc_id();
        let mut props = NodeKind::Page.default_props();
        props.name = "Page 1".into();
        doc.apply(&Op::Insert { id: page, kind: NodeKind::Page, parent: NodeId::ROOT, index: 0, props: Box::new(props) })
            .expect("valid initial page");
        doc.version = 0;
        doc.change_log.clear();
        doc
    }

    /// Nodes changed after `version`, or `None` if that's further back than
    /// the change log remembers (callers should then treat everything as changed).
    pub fn changed_since(&self, version: u64) -> Option<HashSet<NodeId>> {
        if version == self.version {
            return Some(HashSet::new());
        }
        let oldest = self.change_log.front()?.0;
        if version + 1 < oldest || version > self.version {
            return None;
        }
        Some(self.change_log.iter().filter(|(v, _)| *v > version).map(|(_, id)| *id).collect())
    }

    fn log_change(&mut self, id: NodeId) {
        self.change_log.push_back((self.version, id));
        while self.change_log.len() > CHANGE_LOG_LEN {
            self.change_log.pop_front();
        }
    }

    /// Incremented on every applied op.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn client(&self) -> u32 {
        self.client
    }

    /// Switch the id namespace (e.g. a new session editing a loaded file).
    pub fn set_client(&mut self, client: u32) {
        self.client = client;
        self.next_seq = self.nodes.keys().chain(self.assets.keys()).filter(|id| id.client == client).map(|id| id.seq + 1).max().unwrap_or(1);
    }

    pub fn alloc_id(&mut self) -> NodeId {
        let id = NodeId::new(self.client, self.next_seq);
        self.next_seq += 1;
        id
    }

    /// Adds an encoded image (PNG, JPEG, WebP, GIF) and returns its hash.
    /// Adding the same bytes twice returns the same hash.
    pub fn add_image(&mut self, bytes: Vec<u8>) -> Result<String, DocumentError> {
        let (hash, asset) = crate::ImageAsset::new(bytes).map_err(DocumentError::Image)?;
        self.images.entry(hash.clone()).or_insert(asset);
        Ok(hash)
    }

    pub fn image(&self, hash: &str) -> Option<&crate::ImageAsset> {
        self.images.get(hash)
    }

    /// Hashes of the images used by image paints, sorted.
    pub fn used_images(&self) -> Vec<String> {
        let mut used: Vec<String> = self
            .nodes
            .values()
            .flat_map(|n| n.props.fills.iter().chain(&n.props.strokes))
            .filter_map(|p| p.image().map(|i| i.image_hash.clone()))
            .filter(|h| self.images.contains_key(h))
            .collect();
        used.sort();
        used.dedup();
        used
    }

    pub fn asset(&self, id: NodeId) -> Option<&crate::Asset> {
        self.assets.get(&id)
    }

    /// Every style and variable, in creation order.
    pub fn assets(&self) -> Vec<(NodeId, &crate::Asset)> {
        let mut v: Vec<_> = self.assets.iter().map(|(id, a)| (*id, a)).collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }

    pub fn has_assets(&self) -> bool {
        !self.assets.is_empty()
    }

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn node(&self, id: NodeId) -> Result<&Node, DocumentError> {
        self.nodes.get(&id).ok_or(DocumentError::NotFound(id))
    }

    pub fn root(&self) -> &Node {
        &self.nodes[&NodeId::ROOT]
    }

    pub fn pages(&self) -> &[NodeId] {
        &self.root().children
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    /// First node (pre-order) with this exact name.
    pub fn find_by_name(&self, name: &str) -> Option<NodeId> {
        self.descendants(NodeId::ROOT).into_iter().find(|id| self.nodes[id].props.name == name)
    }

    /// The page containing `id` (or `id` itself if it is a page).
    pub fn page_of(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let n = self.get(id)?;
            if n.kind == NodeKind::Page {
                return Some(id);
            }
            id = n.parent?;
        }
    }

    /// True if `ancestor` is `id` or one of its ancestors.
    pub fn is_ancestor(&self, ancestor: NodeId, mut id: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.get(id).and_then(|n| n.parent) {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Pre-order traversal of the subtree rooted at `id` (including `id`).
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![];
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.get(id) {
                out.push(id);
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    /// Transform from the node's local space to its page's space.
    pub fn page_transform(&self, id: NodeId) -> Affine {
        let mut t = Affine::IDENTITY;
        let mut cur = self.get(id);
        while let Some(n) = cur {
            if matches!(n.kind, NodeKind::Page | NodeKind::Document) {
                break;
            }
            t = n.local_transform() * t;
            cur = n.parent.and_then(|p| self.get(p));
        }
        t
    }

    /// Axis-aligned bounds of a node in page coordinates (ignores children
    /// overflowing unclipped containers).
    pub fn page_bounds(&self, id: NodeId) -> Option<Rect> {
        let n = self.get(id)?;
        if matches!(n.kind, NodeKind::Page | NodeKind::Document) {
            return None;
        }
        Some(self.page_transform(id).transform_rect_bbox(n.local_rect()))
    }

    fn check_parent(&self, child: NodeId, child_kind: NodeKind, parent: NodeId) -> Result<(), DocumentError> {
        let p = self.node(parent)?;
        let ok = match child_kind {
            NodeKind::Document => false,
            NodeKind::Page => p.kind == NodeKind::Document,
            // Boolean operations combine shapes: no frames, components or instances inside.
            _ if p.kind == NodeKind::BooleanOperation => {
                matches!(child_kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Vector | NodeKind::Text | NodeKind::Group | NodeKind::BooleanOperation)
            }
            _ => matches!(p.kind, NodeKind::Page | NodeKind::Group) || p.kind.is_frame_like(),
        };
        if ok {
            Ok(())
        } else {
            Err(DocumentError::InvalidParent { child, child_kind, parent, parent_kind: p.kind })
        }
    }

    /// Applies an op and returns the ops that undo it (to be applied in order).
    pub fn apply(&mut self, op: &Op) -> Result<Vec<Op>, DocumentError> {
        let affected = match op {
            Op::Remove { id } => self.descendants(*id),
            Op::SetAsset { .. } => vec![],
            other => vec![other.target()],
        };
        let inverse = match op {
            Op::Insert { id, kind, parent, index, props } => {
                if self.nodes.contains_key(id) || self.assets.contains_key(id) {
                    return Err(DocumentError::DuplicateId(*id));
                }
                self.check_parent(*id, *kind, *parent)?;
                let siblings = &mut self.nodes.get_mut(parent).expect("checked").children;
                let index = (*index).min(siblings.len());
                siblings.insert(index, *id);
                self.nodes.insert(
                    *id,
                    Node { id: *id, kind: *kind, parent: Some(*parent), children: vec![], props: (**props).clone() },
                );
                if id.client == self.client {
                    self.next_seq = self.next_seq.max(id.seq + 1);
                }
                vec![Op::Remove { id: *id }]
            }
            Op::Remove { id } => {
                let node = self.node(*id)?;
                let parent = node.parent.ok_or(DocumentError::Root)?;
                if node.kind == NodeKind::Page && self.pages().len() <= 1 {
                    return Err(DocumentError::LastPage);
                }
                // Inverse: re-insert the subtree in pre-order, each at its index.
                let mut inverse = vec![];
                for nid in self.descendants(*id) {
                    let n = &self.nodes[&nid];
                    let p = n.parent.expect("non-root");
                    let index = self.nodes[&p].children.iter().position(|c| *c == nid).expect("child listed");
                    inverse.push(Op::Insert { id: nid, kind: n.kind, parent: p, index, props: Box::new(n.props.clone()) });
                }
                for nid in self.descendants(*id) {
                    self.nodes.remove(&nid);
                }
                self.nodes.get_mut(&parent).expect("parent exists").children.retain(|c| c != id);
                inverse
            }
            Op::Set { id, patch } => {
                let node = self.nodes.get_mut(id).ok_or(DocumentError::NotFound(*id))?;
                let inv = node.props.apply(patch);
                vec![Op::Set { id: *id, patch: Box::new(inv) }]
            }
            Op::SetKind { id, kind } => {
                let node = self.nodes.get_mut(id).ok_or(DocumentError::NotFound(*id))?;
                if matches!(node.kind, NodeKind::Document | NodeKind::Page) || matches!(kind, NodeKind::Document | NodeKind::Page) {
                    return Err(DocumentError::Root);
                }
                if !node.children.is_empty() && !kind.is_container() {
                    return Err(DocumentError::InvalidParent { child: node.children[0], child_kind: node.kind, parent: *id, parent_kind: *kind });
                }
                let old = std::mem::replace(&mut node.kind, *kind);
                vec![Op::SetKind { id: *id, kind: old }]
            }
            Op::SetAsset { id, asset } => {
                if self.nodes.contains_key(id) {
                    return Err(DocumentError::DuplicateId(*id));
                }
                let old = match asset {
                    Some(a) => self.assets.insert(*id, (**a).clone()),
                    None => self.assets.remove(id),
                };
                if id.client == self.client {
                    self.next_seq = self.next_seq.max(id.seq + 1);
                }
                vec![Op::SetAsset { id: *id, asset: old.map(Box::new) }]
            }
            Op::Move { id, parent, index } => {
                let node = self.node(*id)?;
                let old_parent = node.parent.ok_or(DocumentError::Root)?;
                let kind = node.kind;
                self.check_parent(*id, kind, *parent)?;
                if self.is_ancestor(*id, *parent) {
                    return Err(DocumentError::Cycle(*id));
                }
                let old_siblings = &mut self.nodes.get_mut(&old_parent).expect("exists").children;
                let old_index = old_siblings.iter().position(|c| c == id).expect("child listed");
                old_siblings.remove(old_index);
                let siblings = &mut self.nodes.get_mut(parent).expect("checked").children;
                let index = (*index).min(siblings.len());
                siblings.insert(index, *id);
                self.nodes.get_mut(id).expect("exists").parent = Some(*parent);
                vec![Op::Move { id: *id, parent: old_parent, index: old_index }]
            }
        };
        self.version += 1;
        for id in affected {
            self.log_change(id);
        }
        Ok(inverse)
    }

    /// Applies a sequence of ops atomically: on error, everything applied so
    /// far is rolled back. Returns the combined inverse.
    pub fn apply_all(&mut self, ops: &[Op]) -> Result<Vec<Op>, DocumentError> {
        let mut undo: Vec<Vec<Op>> = vec![];
        for op in ops {
            match self.apply(op) {
                Ok(inv) => undo.push(inv),
                Err(e) => {
                    for inv in undo.into_iter().rev() {
                        self.apply_all(&inv).expect("rollback of applied ops");
                    }
                    return Err(e);
                }
            }
        }
        Ok(undo.into_iter().rev().flatten().collect())
    }

    // ---- File format -------------------------------------------------------

    pub fn to_file(&self) -> DocumentFile {
        let nodes = self
            .descendants(NodeId::ROOT)
            .into_iter()
            .map(|id| NodeData::from_node(&self.nodes[&id]))
            .collect();
        let assets = self.assets().into_iter().map(|(id, a)| AssetData { id, asset: a.clone() }).collect();
        DocumentFile { format: "freegma".into(), version: 1, nodes, assets }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.to_file()).expect("serializable")
    }

    pub fn from_file(mut file: DocumentFile, client: u32) -> Result<Self, DocumentError> {
        if file.format != "freegma" {
            return Err(DocumentError::Format(format!("unknown format '{}'", file.format)));
        }
        let mut it = std::mem::take(&mut file.nodes).into_iter();
        let root = it.next().ok_or_else(|| DocumentError::Format("empty file".into()))?;
        if root.id != NodeId::ROOT || root.kind != NodeKind::Document {
            return Err(DocumentError::Format("first node must be the DOCUMENT root 0:0".into()));
        }
        let mut doc = Self { nodes: HashMap::new(), client, next_seq: 1, version: 0, change_log: VecDeque::new(), images: HashMap::new(), assets: HashMap::new() };
        doc.nodes.insert(NodeId::ROOT, root.into_node());
        for data in it {
            let parent = data.parent.ok_or_else(|| DocumentError::Format(format!("node {} has no parent", data.id)))?;
            let n = data.into_node();
            doc.apply(&Op::Insert { id: n.id, kind: n.kind, parent, index: usize::MAX, props: Box::new(n.props) })?;
        }
        if doc.pages().is_empty() {
            return Err(DocumentError::Format("document has no pages".into()));
        }
        for a in file.assets {
            doc.apply(&Op::SetAsset { id: a.id, asset: Some(Box::new(a.asset)) })?;
        }
        doc.set_client(client);
        doc.version = 0;
        doc.change_log.clear();
        Ok(doc)
    }

    pub fn from_json(s: &str, client: u32) -> Result<Self, DocumentError> {
        let file: DocumentFile = serde_json::from_str(s).map_err(|e| DocumentError::Format(e.to_string()))?;
        Self::from_file(file, client)
    }

    /// Encodes the document for saving: plain JSON, or a zip with
    /// `document.json` and `images/<hash>.<ext>` when it uses images.
    pub fn to_bytes(&self) -> Vec<u8> {
        let used = self.used_images();
        if used.is_empty() {
            return self.to_json().into_bytes();
        }
        use std::io::Write as _;
        use zip::write::SimpleFileOptions;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        // Images are already compressed.
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let write = |zip: &mut zip::ZipWriter<_>, name: &str, opts, data: &[u8]| -> zip::result::ZipResult<()> {
            zip.start_file(name, opts)?;
            zip.write_all(data)?;
            Ok(())
        };
        write(&mut zip, "document.json", deflated, self.to_json().as_bytes()).expect("in-memory zip");
        for hash in used {
            let img = &self.images[&hash];
            write(&mut zip, &format!("images/{hash}.{}", img.ext), stored, &img.bytes).expect("in-memory zip");
        }
        zip.finish().expect("in-memory zip").into_inner()
    }

    /// Reads a saved document (plain JSON or zip, see [`Document::to_bytes`]).
    pub fn from_bytes(bytes: &[u8], client: u32) -> Result<Self, DocumentError> {
        if !bytes.starts_with(b"PK") {
            let s = std::str::from_utf8(bytes).map_err(|_| DocumentError::Format("not a Freegma file".into()))?;
            return Self::from_json(s, client);
        }
        use std::io::Read as _;
        let err = |e: zip::result::ZipError| DocumentError::Format(e.to_string());
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(err)?;
        let mut json = String::new();
        zip.by_name("document.json")
            .map_err(err)?
            .read_to_string(&mut json)
            .map_err(|e| DocumentError::Format(e.to_string()))?;
        let mut doc = Self::from_json(&json, client)?;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(err)?;
            if f.is_dir() || !f.name().map_err(err)?.starts_with("images/") {
                continue;
            }
            let mut data = Vec::new();
            f.read_to_end(&mut data).map_err(|e| DocumentError::Format(e.to_string()))?;
            doc.add_image(data)?;
        }
        Ok(doc)
    }
}

/// On-disk representation: nodes in pre-order (children order = file order).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentFile {
    pub format: String,
    pub version: u32,
    pub nodes: Vec<NodeData>,
    /// Styles and variables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AssetData>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetData {
    pub id: NodeId,
    #[serde(flatten)]
    pub asset: crate::Asset,
}

/// A node as stored/exchanged: only properties that differ from the kind's
/// defaults are written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeData {
    pub id: NodeId,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    #[serde(flatten)]
    pub props: PropsPatch,
}

impl NodeData {
    pub fn from_node(n: &Node) -> Self {
        Self { id: n.id, kind: n.kind, parent: n.parent, props: n.props.diff(&n.kind.default_props()) }
    }

    pub fn into_node(self) -> Node {
        let mut props = self.kind.default_props();
        props.apply(&self.props);
        Node { id: self.id, kind: self.kind, parent: self.parent, children: vec![], props }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Paint};

    fn insert(doc: &mut Document, kind: NodeKind, parent: NodeId) -> NodeId {
        let id = doc.alloc_id();
        doc.apply(&Op::Insert { id, kind, parent, index: usize::MAX, props: Box::new(kind.default_props()) }).unwrap();
        id
    }

    #[test]
    fn images_roundtrip_through_zip() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let hash = doc.add_image(crate::images::sample_png()).unwrap();
        assert_eq!(doc.add_image(crate::images::sample_png()).unwrap(), hash, "content-addressed");
        assert_eq!((doc.image(&hash).unwrap().width, doc.image(&hash).unwrap().height), (2, 1));
        assert!(doc.add_image(b"not an image".to_vec()).is_err());
        // Unused images aren't saved: plain JSON.
        assert!(doc.to_bytes().starts_with(b"{"));
        let r = insert(&mut doc, NodeKind::Rectangle, page);
        let patch = PropsPatch { fills: Some(vec![Paint::Image(crate::ImagePaint::new(hash.clone()))]), ..Default::default() };
        doc.apply(&Op::Set { id: r, patch: Box::new(patch) }).unwrap();
        let bytes = doc.to_bytes();
        assert!(bytes.starts_with(b"PK"));
        let back = Document::from_bytes(&bytes, 1).unwrap();
        assert_eq!(back.image(&hash).unwrap().bytes, doc.image(&hash).unwrap().bytes);
        assert_eq!(back.to_json(), doc.to_json());
        assert!(Document::from_bytes(doc.to_json().as_bytes(), 1).is_ok(), "plain JSON still loads");
    }

    #[test]
    fn remove_and_undo_restores_subtree() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let frame = insert(&mut doc, NodeKind::Frame, page);
        let a = insert(&mut doc, NodeKind::Rectangle, frame);
        let b = insert(&mut doc, NodeKind::Ellipse, frame);
        let before = doc.to_json();
        let inv = doc.apply(&Op::Remove { id: frame }).unwrap();
        assert!(doc.get(a).is_none());
        doc.apply_all(&inv).unwrap();
        assert_eq!(doc.to_json(), before);
        assert_eq!(doc.node(frame).unwrap().children, vec![a, b]);
    }

    #[test]
    fn rejects_invalid_structure() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let rect = insert(&mut doc, NodeKind::Rectangle, page);
        let frame = insert(&mut doc, NodeKind::Frame, page);
        let id = doc.alloc_id();
        let bad = Op::Insert { id, kind: NodeKind::Ellipse, parent: rect, index: 0, props: Box::default() };
        assert!(matches!(doc.apply(&bad), Err(DocumentError::InvalidParent { .. })));
        let inner = insert(&mut doc, NodeKind::Frame, frame);
        assert!(matches!(doc.apply(&Op::Move { id: frame, parent: inner, index: 0 }), Err(DocumentError::Cycle(_))));
        assert!(matches!(doc.apply(&Op::Remove { id: page }), Err(DocumentError::LastPage)));
    }

    #[test]
    fn apply_all_rolls_back_on_error() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let before = doc.to_json();
        let id = doc.alloc_id();
        let ops = vec![
            Op::Insert { id, kind: NodeKind::Frame, parent: page, index: 0, props: Box::default() },
            Op::Set { id: NodeId::new(9, 9), patch: Box::default() },
        ];
        assert!(doc.apply_all(&ops).is_err());
        assert_eq!(doc.to_json(), before);
    }

    #[test]
    fn file_roundtrip_only_writes_non_defaults() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let r = insert(&mut doc, NodeKind::Rectangle, page);
        let patch = PropsPatch { fills: Some(vec![Paint::solid(Color::from_hex_u32(0x0D99FF))]), x: Some(5.0), ..Default::default() };
        doc.apply(&Op::Set { id: r, patch: Box::new(patch) }).unwrap();
        let json = doc.to_json();
        assert!(json.contains("#0D99FF") && !json.contains("font_family"));
        let back = Document::from_json(&json, 2).unwrap();
        assert_eq!(back.to_json(), json);
        assert_eq!(back.node(r).unwrap().props.x, 5.0);
    }

    #[test]
    fn change_log_tracks_nodes() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let v0 = doc.version();
        let f = insert(&mut doc, NodeKind::Frame, page);
        let r = insert(&mut doc, NodeKind::Rectangle, f);
        let v1 = doc.version();
        assert_eq!(doc.changed_since(v0).unwrap(), [f, r].into_iter().collect());
        doc.apply(&Op::Remove { id: f }).unwrap();
        assert_eq!(doc.changed_since(v1).unwrap(), [f, r].into_iter().collect());
        assert!(doc.changed_since(v1).unwrap().len() == 2 && doc.changed_since(doc.version()).unwrap().is_empty());
    }

    #[test]
    fn page_transform_composes_parents() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let f = insert(&mut doc, NodeKind::Frame, page);
        let r = insert(&mut doc, NodeKind::Rectangle, f);
        doc.apply(&Op::Set { id: f, patch: Box::new(PropsPatch { x: Some(100.0), y: Some(50.0), ..Default::default() }) }).unwrap();
        doc.apply(&Op::Set { id: r, patch: Box::new(PropsPatch { x: Some(10.0), ..Default::default() }) }).unwrap();
        let b = doc.page_bounds(r).unwrap();
        assert_eq!((b.x0, b.y0), (110.0, 50.0));
    }
}

#[cfg(test)]
mod perf {
    use super::*;

    /// `cargo test --release -p fg-model perf -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn snapshot_cost_100k() {
        let mut doc = Document::new(1);
        let page = doc.pages()[0];
        let t = std::time::Instant::now();
        let mut last = page;
        for _ in 0..100_000 {
            let id = doc.alloc_id();
            doc.apply(&Op::Insert { id, kind: NodeKind::Rectangle, parent: page, index: usize::MAX, props: Box::new(NodeKind::Rectangle.default_props()) }).unwrap();
            last = id;
        }
        println!("build 100k: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let snaps: Vec<Document> = (0..1000).map(|_| doc.clone()).collect();
        println!("clone x1000: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        for i in 0..1000 {
            doc.apply(&Op::Set { id: last, patch: Box::new(crate::PropsPatch { x: Some(i as f64), ..Default::default() }) }).unwrap();
        }
        println!("1000 edits while 1000 snapshots alive: {:?}", t.elapsed());
        drop(snaps);
    }
}
