//! Boolean operations on node shapes (Figma's BOOLEAN_OPERATION), using
//! linesweeper (robust, keeps curves). Results are cached by a fingerprint of
//! the input geometry, so re-rendering tiles doesn't recompute them.

use fg_model::{BooleanOperation, Document, Node, NodeKind};
use linesweeper::{BinaryOp, FillRule};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use vello_cpu::kurbo::{BezPath, PathEl};

/// Path type of the results, and the trait for their bounding box.
pub use vello_cpu::kurbo::{BezPath as Path, Shape};

const CACHE_ENTRIES: usize = 1024;

fn cache() -> &'static Mutex<HashMap<u64, Arc<BezPath>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Arc<BezPath>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The combined shape of a boolean node, in its local coordinates. Its
/// contours are simple and nested: fill it with the even-odd rule.
pub fn boolean_path(doc: &Document, n: &Node) -> Arc<BezPath> {
    let shapes: Vec<BezPath> = n.children.iter().filter_map(|c| doc.get(*c)).filter(|c| c.props.visible).filter_map(|c| child_shape(doc, c)).collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (n.props.boolean_operation as u8).hash(&mut h);
    for s in &shapes {
        hash_path(s, &mut h);
        0xFFu8.hash(&mut h);
    }
    let key = h.finish();
    if let Some(hit) = cache().lock().expect("boolean cache").get(&key) {
        return hit.clone();
    }
    let result = Arc::new(combine(n.props.boolean_operation, shapes));
    let mut c = cache().lock().expect("boolean cache");
    if c.len() >= CACHE_ENTRIES {
        c.clear();
    }
    c.insert(key, result.clone());
    result
}

/// Shape of a boolean's child in the boolean's coordinates. Groups contribute
/// the union of their children; text isn't supported yet.
fn child_shape(doc: &Document, c: &Node) -> Option<BezPath> {
    let t = c.local_transform();
    let local = match c.kind {
        NodeKind::Text => return None,
        NodeKind::Group => {
            let parts: Vec<BezPath> = c.children.iter().filter_map(|g| doc.get(*g)).filter(|g| g.props.visible).filter_map(|g| child_shape(doc, g)).collect();
            combine(BooleanOperation::Union, parts)
        }
        NodeKind::BooleanOperation => (*boolean_path(doc, c)).clone(),
        _ => {
            let (path, rule) = crate::cpu::outline(doc, c, 0.0);
            let closed = close_all(&path);
            if rule == vello_cpu::peniko::Fill::EvenOdd {
                // Resolve self-overlaps with the node's own rule first.
                op(&closed, &BezPath::new(), FillRule::EvenOdd, BinaryOp::Union).unwrap_or(closed)
            } else {
                closed
            }
        }
    };
    Some(t * local)
}

fn combine(operation: BooleanOperation, shapes: Vec<BezPath>) -> BezPath {
    let mut it = shapes.into_iter();
    let Some(first) = it.next() else { return BezPath::new() };
    let rest: Vec<BezPath> = it.collect();
    if rest.is_empty() {
        // A single shape still gets normalized (consistent even-odd output).
        return op(&first, &BezPath::new(), FillRule::NonZero, BinaryOp::Union).unwrap_or(first);
    }
    match operation {
        BooleanOperation::Union => {
            let mut all = first;
            for s in &rest {
                all.extend(s.iter());
            }
            op(&all, &BezPath::new(), FillRule::NonZero, BinaryOp::Union).unwrap_or_default()
        }
        BooleanOperation::Subtract => {
            let mut others = BezPath::new();
            for s in &rest {
                others.extend(s.iter());
            }
            op(&first, &others, FillRule::NonZero, BinaryOp::Difference).unwrap_or_default()
        }
        BooleanOperation::Intersect => rest.iter().fold(first, |acc, s| op(&acc, s, FillRule::NonZero, BinaryOp::Intersection).unwrap_or_default()),
        BooleanOperation::Exclude => rest.iter().fold(first, |acc, s| op(&acc, s, FillRule::NonZero, BinaryOp::Xor).unwrap_or_default()),
    }
}

/// One linesweeper operation; the output contours concatenated.
fn op(a: &BezPath, b: &BezPath, rule: FillRule, operation: BinaryOp) -> Option<BezPath> {
    let contours = linesweeper::binary_op(a, b, rule, operation).ok()?;
    let mut out = BezPath::new();
    for c in contours.contours() {
        out.extend(c.path.iter());
    }
    Some(out)
}

/// Closes every open subpath (boolean inputs must be closed).
fn close_all(path: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let mut open = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if open {
                    out.close_path();
                }
                open = false;
                out.push(*el);
            }
            PathEl::ClosePath => {
                open = false;
                out.close_path();
            }
            _ => {
                open = true;
                out.push(*el);
            }
        }
    }
    if open {
        out.close_path();
    }
    out
}

fn hash_path(p: &BezPath, h: &mut impl Hasher) {
    for el in p.elements() {
        let pts: &[vello_cpu::kurbo::Point] = match el {
            PathEl::MoveTo(p) => {
                0u8.hash(h);
                std::slice::from_ref(p)
            }
            PathEl::LineTo(p) => {
                1u8.hash(h);
                std::slice::from_ref(p)
            }
            PathEl::QuadTo(a, b) => {
                2u8.hash(h);
                for q in [a, b] {
                    q.x.to_bits().hash(h);
                    q.y.to_bits().hash(h);
                }
                &[]
            }
            PathEl::CurveTo(a, b, c) => {
                3u8.hash(h);
                for q in [a, b, c] {
                    q.x.to_bits().hash(h);
                    q.y.to_bits().hash(h);
                }
                &[]
            }
            PathEl::ClosePath => {
                4u8.hash(h);
                &[]
            }
        };
        for q in pts {
            q.x.to_bits().hash(h);
            q.y.to_bits().hash(h);
        }
    }
}
