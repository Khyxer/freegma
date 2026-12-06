//! Variants: components inside a COMPONENT_SET whose names encode property
//! values, e.g. "size=lg, state=hover" (same convention as Figma).

use fg_model::{Document, NodeId, NodeKind};
use std::collections::BTreeMap;

pub type VariantProps = BTreeMap<String, String>;

/// Parses "size=lg, state=hover". Returns None if the name isn't a variant name.
pub fn parse(name: &str) -> Option<VariantProps> {
    let mut out = VariantProps::new();
    for part in name.split(',') {
        let (k, v) = part.split_once('=')?;
        let (k, v) = (k.trim(), v.trim());
        if k.is_empty() {
            return None;
        }
        out.insert(k.to_string(), v.to_string());
    }
    (!out.is_empty()).then_some(out)
}

pub fn format(props: &VariantProps) -> String {
    props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")
}

/// The component set containing component `id`, if any.
pub fn set_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let n = doc.get(id)?;
    (n.kind == NodeKind::Component).then_some(())?;
    let p = n.parent?;
    (doc.get(p)?.kind == NodeKind::ComponentSet).then_some(p)
}

/// (component id, its variant properties) for every variant in a set.
pub fn variants(doc: &Document, set: NodeId) -> Vec<(NodeId, VariantProps)> {
    doc.get(set)
        .map(|s| s.children.clone())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|c| {
            let n = doc.get(c)?;
            (n.kind == NodeKind::Component).then(|| (c, parse(&n.props.name).unwrap_or_default()))
        })
        .collect()
}

/// All property names with their possible values, in first-seen order.
pub fn options(doc: &Document, set: NodeId) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (_, props) in variants(doc, set) {
        for (k, v) in props {
            let vals = out.entry(k).or_default();
            if !vals.contains(&v) {
                vals.push(v);
            }
        }
    }
    out
}

/// Variant matching `wanted` exactly, or else the one sharing the most values
/// (preferring a match on the properties that were just changed).
pub fn find(doc: &Document, set: NodeId, wanted: &VariantProps, changed: &[String]) -> Option<NodeId> {
    let vs = variants(doc, set);
    if let Some((id, _)) = vs.iter().find(|(_, p)| p == wanted) {
        return Some(*id);
    }
    vs.iter()
        .filter(|(_, p)| changed.iter().all(|k| p.get(k) == wanted.get(k)))
        .max_by_key(|(_, p)| wanted.iter().filter(|(k, v)| p.get(*k) == Some(v)).count())
        .map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        let p = parse("size=lg,  state = hover").unwrap();
        assert_eq!(p["state"], "hover");
        assert_eq!(format(&p), "size=lg, state=hover");
        assert!(parse("Button").is_none());
    }
}
