//! Selection navigation as pure functions over the document: layer-panel
//! ranges, Tab / Enter / parent walking and "select all" scope.

use fg_model::{Document, NodeId, NodeKind};

/// Layers between `anchor` and `to` (both included) among the visible panel
/// rows, in row order. If `anchor` isn't visible the result is just `to`.
pub(crate) fn range_between(rows: &[(usize, NodeId, bool)], anchor: NodeId, to: NodeId) -> Vec<NodeId> {
    let pos = |id: NodeId| rows.iter().position(|r| r.1 == id);
    match (pos(anchor), pos(to)) {
        (Some(a), Some(b)) => rows[a.min(b)..=a.max(b)].iter().map(|r| r.1).collect(),
        _ => vec![to],
    }
}

/// Next (`forward`) or previous sibling in panel order (top-most layer first),
/// wrapping around. None when the layer has no other sibling.
pub(crate) fn sibling(doc: &Document, id: NodeId, forward: bool) -> Option<NodeId> {
    let parent = doc.get(id)?.parent?;
    // Children are stored bottom to top; the panel (and Tab) goes top to bottom.
    let siblings: Vec<NodeId> = doc.get(parent)?.children.iter().rev().copied().filter(|c| doc.get(*c).is_some_and(|n| n.props.visible && !n.props.locked)).collect();
    let i = siblings.iter().position(|c| *c == id)?;
    let n = siblings.len();
    (n > 1).then(|| siblings[if forward { (i + 1) % n } else { (i + n - 1) % n }])
}

/// Tab / Shift+Tab: moves the selection to the next/previous sibling of its
/// first layer. With nothing selected, picks the first (or last) top-level layer.
pub(crate) fn tab_target(doc: &Document, page: NodeId, selection: &[NodeId], forward: bool) -> Option<NodeId> {
    match selection.first() {
        Some(id) => sibling(doc, *id, forward),
        None => {
            let top: Vec<NodeId> = doc.get(page)?.children.iter().rev().copied().filter(|c| doc.get(*c).is_some_and(|n| n.props.visible && !n.props.locked)).collect();
            if forward { top.first() } else { top.last() }.copied()
        }
    }
}

/// Enter: the children of the selected layers that have any (visible, unlocked ones).
pub(crate) fn children_of(doc: &Document, selection: &[NodeId]) -> Vec<NodeId> {
    let kids: Vec<NodeId> = selection
        .iter()
        .filter_map(|id| doc.get(*id))
        .filter(|n| !matches!(n.kind, NodeKind::Instance) || !n.children.is_empty())
        .flat_map(|n| n.children.iter().copied())
        .filter(|c| doc.get(*c).is_some_and(|n| n.props.visible && !n.props.locked))
        .collect();
    kids
}

/// Shift+Enter / `\`: the parent of the selection, unless it's the page.
pub(crate) fn parent_of(doc: &Document, selection: &[NodeId]) -> Option<NodeId> {
    let p = doc.get(*selection.first()?)?.parent?;
    doc.get(p).filter(|n| n.kind != NodeKind::Page).map(|n| n.id)
}

/// Ctrl+A: every visible, unlocked sibling of the first selected layer (all
/// the page's top-level layers when nothing is selected).
pub(crate) fn select_all_scope(doc: &Document, page: NodeId, selection: &[NodeId]) -> Vec<NodeId> {
    let parent = selection.first().and_then(|id| doc.get(*id)).and_then(|n| n.parent).unwrap_or(page);
    doc.get(parent).map(|p| p.children.iter().copied().filter(|c| doc.get(*c).is_some_and(|n| n.props.visible && !n.props.locked)).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fg_api::Engine;
    use serde_json::json;

    fn setup() -> (Engine, Vec<NodeId>) {
        let mut e = Engine::new(Document::new(1));
        e.execute(
            serde_json::from_value(json!({"command": "create_nodes", "nodes": [
                {"type": "RECTANGLE", "name": "a"},
                {"type": "FRAME", "name": "F", "children": [
                    {"type": "RECTANGLE", "name": "x"},
                    {"type": "RECTANGLE", "name": "y", "locked": true},
                    {"type": "RECTANGLE", "name": "z"}]},
                {"type": "RECTANGLE", "name": "c"},
            ]}))
            .unwrap(),
            "test",
        )
        .unwrap();
        let ids = (2..=8).map(|n| format!("1:{n}").parse().unwrap()).collect();
        (e, ids)
    }

    #[test]
    fn ranges_over_visible_rows() {
        let (e, ids) = setup();
        let [a, f, x, _y, _z, c] = [ids[0], ids[1], ids[2], ids[3], ids[4], ids[5]];
        // Panel order (top first): c, F, z, y, x, a.
        let rows: Vec<_> = [c, f, ids[4], ids[3], x, a].iter().map(|id| (0, *id, false)).collect();
        assert_eq!(range_between(&rows, c, x), vec![c, f, ids[4], ids[3], x]);
        assert_eq!(range_between(&rows, x, c), vec![c, f, ids[4], ids[3], x]);
        assert_eq!(range_between(&rows, a, a), vec![a]);
        // An anchor that's no longer visible falls back to the clicked row.
        assert_eq!(range_between(&rows, "9:9".parse().unwrap(), f), vec![f]);
        let _ = e;
    }

    #[test]
    fn sibling_walk_wraps_and_skips_locked() {
        let (e, ids) = setup();
        let doc = e.document();
        let (a, f, x, z, c) = (ids[0], ids[1], ids[2], ids[4], ids[5]);
        // Top-level, top to bottom: c, F, a.
        assert_eq!(sibling(doc, c, true), Some(f));
        assert_eq!(sibling(doc, f, true), Some(a));
        assert_eq!(sibling(doc, a, true), Some(c));
        assert_eq!(sibling(doc, c, false), Some(a));
        // Inside F, the locked "y" is skipped: z, x.
        assert_eq!(sibling(doc, z, true), Some(x));
        assert_eq!(sibling(doc, x, true), Some(z));
        let page = e.current_page();
        assert_eq!(tab_target(doc, page, &[], true), Some(c));
        assert_eq!(tab_target(doc, page, &[], false), Some(a));
        assert_eq!(tab_target(doc, page, &[f], true), Some(a));
    }

    #[test]
    fn children_parent_and_select_all() {
        let (e, ids) = setup();
        let doc = e.document();
        let page = e.current_page();
        let (a, f, x, z) = (ids[0], ids[1], ids[2], ids[4]);
        assert_eq!(children_of(doc, &[f]), vec![x, z]);
        assert!(children_of(doc, &[a]).is_empty());
        assert_eq!(parent_of(doc, &[x]), Some(f));
        assert_eq!(parent_of(doc, &[f]), None, "the page isn't selectable");
        assert_eq!(select_all_scope(doc, page, &[]), vec![a, f, ids[5]]);
        assert_eq!(select_all_scope(doc, page, &[z]), vec![x, z], "siblings of the selection, minus locked");
    }
}
