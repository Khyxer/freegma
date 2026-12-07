use crate::{Asset, NodeId, NodeKind, Props, PropsPatch};

/// A primitive, invertible change to a document.
///
/// Children order is bottom to top: index 0 is drawn first (furthest back).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Insert a single node (without children) under `parent` at `index`.
    Insert { id: NodeId, kind: NodeKind, parent: NodeId, index: usize, props: Box<Props> },
    /// Remove a node and its whole subtree.
    Remove { id: NodeId },
    /// Change some properties of a node.
    Set { id: NodeId, patch: Box<PropsPatch> },
    /// Move a node to `parent` at `index` (index counted after removal from the old parent).
    Move { id: NodeId, parent: NodeId, index: usize },
    /// Change a node's type (e.g. frame → component), keeping id, props and children.
    SetKind { id: NodeId, kind: NodeKind },
    /// Create (Some, no asset with this id yet), replace (Some) or delete (None) a style or variable.
    SetAsset { id: NodeId, asset: Option<Box<Asset>> },
}

impl Op {
    /// The node this op primarily affects.
    pub fn target(&self) -> NodeId {
        match self {
            Op::Insert { id, .. } | Op::Remove { id } | Op::Set { id, .. } | Op::Move { id, .. } | Op::SetKind { id, .. } | Op::SetAsset { id, .. } => *id,
        }
    }
}
