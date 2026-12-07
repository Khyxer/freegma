//! Styles and variables: commands, binding validation and resolution.
//!
//! Layers point at styles (`fill_style_id`…) and variables
//! (`bound_variables`); after every change, [`resolve_bindings`] writes the
//! resolved values into the layers' own properties as ordinary ops, so they
//! are undoable, visible to agents and the renderer stays unaware of them.

use crate::commands::*;
use crate::engine::{Tx, fit_text};
use crate::ApiError;
use fg_model::assets::{self, Asset, Mode, STYLE_SLOTS, Variable, VariableCollection, alias_of};
use fg_model::{Document, Node, NodeId, NodeKind, Op, PropsPatch, VariableType};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

fn invalid(msg: impl Into<String>) -> ApiError {
    ApiError::Invalid(msg.into())
}

/// Finds an asset by id or (unique) name among those accepted by `pick`.
fn find(doc: &Document, key: &str, what: &str, pick: impl Fn(&Asset) -> bool) -> Result<NodeId, ApiError> {
    if let Ok(id) = key.parse::<NodeId>() {
        return match doc.asset(id) {
            Some(a) if pick(a) => Ok(id),
            _ => Err(invalid(format!("{key} is not a {what}"))),
        };
    }
    let found: Vec<NodeId> = doc.assets().into_iter().filter(|(_, a)| pick(a) && a.name() == key).map(|(id, _)| id).collect();
    match found.as_slice() {
        [id] => Ok(*id),
        [] => Err(invalid(format!("no {what} named '{key}'"))),
        _ => Err(invalid(format!("several {what}s are named '{key}'; use the id"))),
    }
}

fn collection(doc: &Document, id: NodeId) -> Option<&VariableCollection> {
    match doc.asset(id) {
        Some(Asset::VariableCollection(c)) => Some(c),
        _ => None,
    }
}

fn variable(doc: &Document, id: NodeId) -> Option<&Variable> {
    match doc.asset(id) {
        Some(Asset::Variable(v)) => Some(v),
        _ => None,
    }
}

fn set_asset(tx: &mut Tx, id: NodeId, asset: Option<Asset>) -> Result<(), ApiError> {
    tx.apply(Op::SetAsset { id, asset: asset.map(Box::new) })
}

// ---- Resolution ---------------------------------------------------------------

/// Mode of `coll` for layer `node`: the nearest explicit mode on it or an ancestor.
fn mode_for(doc: &Document, node: NodeId, coll_id: NodeId, coll: &VariableCollection) -> String {
    let key = coll_id.to_string();
    let mut cur = Some(node);
    while let Some(n) = cur.and_then(|id| doc.get(id)) {
        if let Some(mode) = n.props.explicit_variable_modes.get(&key).and_then(|m| coll.mode(m)) {
            return mode.mode_id.clone();
        }
        cur = n.parent;
    }
    coll.default_mode_id.clone()
}

/// Value of a variable (aliases followed) as seen by layer `node`, or in
/// `mode` / the default modes when there is no layer.
pub fn variable_value(doc: &Document, mut var: NodeId, node: Option<NodeId>, mode: Option<&str>) -> Option<Value> {
    for _ in 0..16 {
        let v = variable(doc, var)?;
        let c = collection(doc, v.collection_id)?;
        let m = match (node, mode) {
            (Some(n), _) => mode_for(doc, n, v.collection_id, c),
            (None, Some(m)) if c.mode(m).is_some() => c.mode(m)?.mode_id.clone(),
            _ => c.default_mode_id.clone(),
        };
        let val = v.values_by_mode.get(&m).or_else(|| v.values_by_mode.get(&c.default_mode_id)).or_else(|| v.values_by_mode.values().next())?;
        match alias_of(val) {
            Some(a) => var = a,
            None => return Some(val.clone()),
        }
    }
    None
}

fn props_json(n: &Node) -> Map<String, Value> {
    match serde_json::to_value(n.props.to_patch()).expect("serializable") {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// Properties a layer's styles and variables say it should have.
fn binding_values(doc: &Document, n: &Node, current: &Map<String, Value>) -> Map<String, Value> {
    let p = &n.props;
    let mut m = Map::new();
    for (slot, id) in [("fill", p.fill_style_id), ("stroke", p.stroke_style_id), ("effect", p.effect_style_id), ("text", p.text_style_id)] {
        match (slot, id.and_then(|id| doc.asset(id))) {
            ("fill", Some(Asset::PaintStyle(s))) => {
                m.insert("fills".into(), json!(s.paints));
            }
            ("stroke", Some(Asset::PaintStyle(s))) => {
                m.insert("strokes".into(), json!(s.paints));
            }
            ("effect", Some(Asset::EffectStyle(s))) => {
                m.insert("effects".into(), json!(s.effects));
            }
            ("text", Some(Asset::TextStyle(s))) if n.kind == NodeKind::Text => m.extend(s.props()),
            _ => {}
        }
    }
    for (key, var) in &p.bound_variables {
        let Some(value) = variable_value(doc, *var, Some(n.id), None) else { continue };
        match paint_key(key) {
            Some((list, i)) => {
                let mut paints = m.get(list).or_else(|| current.get(list)).cloned().unwrap_or(json!([]));
                let Some(paint) = paints.as_array_mut().and_then(|a| a.get_mut(i)) else { continue };
                if paint.get("type").and_then(Value::as_str) == Some("SOLID") {
                    paint["color"] = value;
                } else {
                    *paint = json!({"type": "SOLID", "color": value});
                }
                m.insert(list.into(), paints);
            }
            None => {
                m.insert(key.clone(), value);
            }
        }
    }
    m
}

/// "fills.2" → ("fills", 2).
fn paint_key(key: &str) -> Option<(&'static str, usize)> {
    let (list, i) = key.split_once('.')?;
    let list = match list {
        "fills" => "fills",
        "strokes" => "strokes",
        _ => return None,
    };
    Some((list, i.parse().ok()?))
}

/// Writes resolved style and variable values into layers: every layer when
/// an asset changed, otherwise the subtrees of layers touched since `from`.
pub(crate) fn resolve_bindings(tx: &mut Tx, from: usize) -> Result<(), ApiError> {
    if !tx.doc.has_assets() {
        return Ok(());
    }
    let roots: Vec<NodeId> = if tx.assets_changed {
        tx.assets_changed = false;
        vec![NodeId::ROOT]
    } else {
        tx.touched[from.min(tx.touched.len())..].to_vec()
    };
    let mut seen = HashSet::new();
    for root in roots {
        if seen.contains(&root) {
            continue;
        }
        for id in tx.doc.descendants(root) {
            if !seen.insert(id) {
                continue;
            }
            let n = tx.doc.node(id)?;
            let p = &n.props;
            if p.bound_variables.is_empty() && p.fill_style_id.is_none() && p.stroke_style_id.is_none() && p.effect_style_id.is_none() && p.text_style_id.is_none() {
                continue;
            }
            let current = props_json(n);
            let wanted = binding_values(tx.doc, n, &current);
            let changes: Map<String, Value> = wanted.into_iter().filter(|(k, v)| current.get(k) != Some(v)).collect();
            if changes.is_empty() {
                continue;
            }
            // A value of the wrong type (e.g. 400.5 for font_weight) is skipped.
            let patch = serde_json::from_value::<PropsPatch>(Value::Object(changes.clone())).unwrap_or_else(|_| {
                let mut patch = PropsPatch::default();
                for (k, v) in changes {
                    if let Ok(p) = serde_json::from_value::<PropsPatch>(json!({ k: v })) {
                        patch.merge(p);
                    }
                }
                patch
            });
            if patch.is_empty() {
                continue;
            }
            let inv = tx.doc.apply(&Op::Set { id, patch: Box::new(patch) })?;
            tx.revert.push(inv);
            tx.touched.push(id);
            fit_text(tx, id)?;
        }
    }
    Ok(())
}

// ---- Validation and detaching ---------------------------------------------------

/// A sample value of a variable type, to check what a property accepts.
fn sample(t: VariableType) -> Value {
    match t {
        VariableType::Color => json!("#000000"),
        VariableType::Float => json!(1),
        VariableType::String => json!(""),
        VariableType::Boolean => json!(false),
    }
}

const NOT_BINDABLE: &[&str] = &[
    "bound_variables",
    "explicit_variable_modes",
    "fill_style_id",
    "stroke_style_id",
    "effect_style_id",
    "text_style_id",
    "component_id",
    "component_source",
    "overridden",
    "component_properties",
    "text_style_ranges",
];

/// Whether a variable of type `t` can be bound to property `key`.
fn check_field(key: &str, t: VariableType) -> Result<(), ApiError> {
    if paint_key(key).is_some() {
        return if t == VariableType::Color { Ok(()) } else { Err(invalid(format!("{key} takes a COLOR variable"))) };
    }
    if NOT_BINDABLE.contains(&key) || serde_json::from_value::<PropsPatch>(json!({ key: sample(t) })).is_err() {
        let t = serde_json::to_value(t).expect("serializable");
        return Err(invalid(format!("a {} variable can't be bound to '{key}' (use a property name, or fills.N / strokes.N for colors)", t.as_str().unwrap_or("?"))));
    }
    Ok(())
}

/// Checks style ids, bound variables and explicit modes in a patch, and
/// turns collection/mode names into ids.
pub(crate) fn validate_bindings(doc: &Document, kind: NodeKind, patch: &mut PropsPatch) -> Result<(), ApiError> {
    for (slot, id) in [("fill_style_id", patch.fill_style_id), ("stroke_style_id", patch.stroke_style_id), ("effect_style_id", patch.effect_style_id), ("text_style_id", patch.text_style_id)] {
        let Some(Some(id)) = id else { continue };
        let ok = match (slot, doc.asset(id)) {
            ("fill_style_id" | "stroke_style_id", Some(Asset::PaintStyle(_))) => true,
            ("effect_style_id", Some(Asset::EffectStyle(_))) => true,
            ("text_style_id", Some(Asset::TextStyle(_))) => kind == NodeKind::Text,
            _ => false,
        };
        if !ok {
            let want = match slot {
                "effect_style_id" => "an EFFECT style",
                "text_style_id" => "a TEXT style (on a TEXT layer)",
                _ => "a PAINT style",
            };
            return Err(invalid(format!("{slot}: {id} is not {want}; see list_styles")));
        }
    }
    if let Some(vars) = &patch.bound_variables {
        for (key, var) in vars {
            let v = variable(doc, *var).ok_or_else(|| invalid(format!("bound_variables: {var} is not a variable; see list_variables")))?;
            check_field(key, v.resolved_type)?;
        }
    }
    if let Some(modes) = &patch.explicit_variable_modes {
        let mut out = BTreeMap::new();
        for (coll, mode) in modes {
            let cid = find(doc, coll, "variable collection", |a| matches!(a, Asset::VariableCollection(_)))?;
            let c = collection(doc, cid).expect("found");
            let m = c.mode(mode).ok_or_else(|| invalid(format!("collection '{}' has no mode '{mode}'", c.name)))?;
            out.insert(cid.to_string(), m.mode_id.clone());
        }
        patch.explicit_variable_modes = Some(out);
    }
    Ok(())
}

/// Setting a property directly detaches the style or variable that set it (like Figma).
pub(crate) fn detach_bindings(props: &fg_model::Props, patch: &mut PropsPatch) {
    let has_style = props.fill_style_id.is_some() || props.stroke_style_id.is_some() || props.effect_style_id.is_some() || props.text_style_id.is_some();
    if !has_style && props.bound_variables.is_empty() {
        return;
    }
    let Value::Object(set) = serde_json::to_value(&*patch).expect("serializable") else { return };
    let current = [
        ("fill_style_id", props.fill_style_id),
        ("stroke_style_id", props.stroke_style_id),
        ("effect_style_id", props.effect_style_id),
        ("text_style_id", props.text_style_id),
    ];
    let mut detach = PropsPatch::default();
    for ((slot, keys), (_, cur)) in STYLE_SLOTS.iter().zip(current) {
        if cur.is_some() && !set.contains_key(*slot) && keys.iter().any(|k| set.contains_key(*k)) {
            match *slot {
                "fill_style_id" => detach.fill_style_id = Some(None),
                "stroke_style_id" => detach.stroke_style_id = Some(None),
                "effect_style_id" => detach.effect_style_id = Some(None),
                _ => detach.text_style_id = Some(None),
            }
        }
    }
    if !set.contains_key("bound_variables") {
        let kept: BTreeMap<String, NodeId> = props
            .bound_variables
            .iter()
            .filter(|(k, _)| !set.contains_key(k.as_str()) && !paint_key(k).is_some_and(|(list, _)| set.contains_key(list)))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        if kept != props.bound_variables {
            detach.bound_variables = Some(kept);
        }
    }
    patch.merge(detach);
}

// ---- Commands -------------------------------------------------------------------

fn value_json(doc: &Document, c: &VariableCollection, v: &Variable) -> Value {
    let mut values = Map::new();
    for m in &c.modes {
        if let Some(val) = v.values_by_mode.get(&m.mode_id) {
            values.insert(m.name.clone(), val.clone());
        }
    }
    let _ = doc;
    Value::Object(values)
}

pub(crate) fn list_variables(doc: &Document) -> Value {
    let all = doc.assets();
    let collections: Vec<Value> = all
        .iter()
        .filter_map(|(cid, a)| match a {
            Asset::VariableCollection(c) => Some((cid, c)),
            _ => None,
        })
        .map(|(cid, c)| {
            let vars: Vec<Value> = all
                .iter()
                .filter_map(|(id, a)| match a {
                    Asset::Variable(v) if v.collection_id == *cid => Some((id, v)),
                    _ => None,
                })
                .map(|(id, v)| {
                    let mut e = json!({"id": id.to_string(), "name": v.name, "type": v.resolved_type, "values": value_json(doc, c, v)});
                    if !v.description.is_empty() {
                        e["description"] = v.description.clone().into();
                    }
                    e
                })
                .collect();
            json!({"id": cid.to_string(), "name": c.name, "modes": c.modes.iter().map(|m| json!({"mode_id": m.mode_id, "name": m.name})).collect::<Vec<_>>(), "default_mode_id": c.default_mode_id, "variables": vars})
        })
        .collect();
    json!({"collections": collections})
}

fn style_type(a: &Asset) -> &'static str {
    match a {
        Asset::PaintStyle(_) => "PAINT",
        Asset::TextStyle(_) => "TEXT",
        Asset::EffectStyle(_) => "EFFECT",
        _ => "",
    }
}

pub(crate) fn style_json(id: NodeId, a: &Asset) -> Value {
    let mut v = serde_json::to_value(a).expect("serializable");
    v["type"] = style_type(a).into();
    let mut out = Map::new();
    out.insert("id".into(), id.to_string().into());
    if let Value::Object(m) = v {
        out.extend(m);
    }
    Value::Object(out)
}

pub(crate) fn list_styles(doc: &Document) -> Value {
    let styles: Vec<Value> = doc.assets().into_iter().filter(|(_, a)| a.is_style()).map(|(id, a)| style_json(id, a)).collect();
    json!({"styles": styles})
}

pub(crate) fn set_variable_collection(tx: &mut Tx, p: SetVariableCollectionParams) -> Result<Value, ApiError> {
    let existing = match &p.id {
        Some(key) => Some(find(tx.doc, key, "variable collection", |a| matches!(a, Asset::VariableCollection(_)))?),
        None => None,
    };
    let (id, mut c) = match existing {
        Some(id) => (id, collection(tx.doc, id).expect("found").clone()),
        None => {
            let name = p.name.clone().ok_or_else(|| invalid("name is required to create a collection"))?;
            let id = tx.doc.alloc_id();
            // Without a mode list, a single "Mode 1" (like Figma).
            let modes = if p.modes.is_some() {
                vec![]
            } else {
                vec![Mode { mode_id: tx.doc.alloc_id().to_string(), name: "Mode 1".into() }]
            };
            let default_mode_id = modes.first().map(|m| m.mode_id.clone()).unwrap_or_default();
            (id, VariableCollection { name, modes, default_mode_id })
        }
    };
    if let Some(name) = p.name {
        c.name = name;
    }
    let old_modes = c.modes.clone();
    if let Some(specs) = p.modes {
        if specs.is_empty() {
            return Err(invalid("a collection needs at least one mode"));
        }
        let mut modes = vec![];
        for s in specs {
            let (mid, name) = match s {
                ModeSpec::Name(n) => (old_modes.iter().find(|m| m.name == n).map(|m| m.mode_id.clone()), n),
                ModeSpec::Mode { mode_id, name } => {
                    if !old_modes.iter().any(|m| m.mode_id == mode_id) {
                        return Err(invalid(format!("collection '{}' has no mode_id {mode_id}", c.name)));
                    }
                    (Some(mode_id), name)
                }
            };
            let mode_id = mid.unwrap_or_else(|| tx.doc.alloc_id().to_string());
            if modes.iter().any(|m: &Mode| m.name == name || m.mode_id == mode_id) {
                return Err(invalid(format!("mode '{name}' is listed twice")));
            }
            modes.push(Mode { mode_id, name });
        }
        c.modes = modes;
    }
    if let Some(d) = p.default_mode {
        c.default_mode_id = c.mode(&d).ok_or_else(|| invalid(format!("no mode '{d}'")))?.mode_id.clone();
    }
    if c.mode(&c.default_mode_id).is_none() {
        c.default_mode_id = c.modes[0].mode_id.clone();
    }
    // Variables: drop values of removed modes, new modes start as a copy of the default's.
    if existing.is_some() && c.modes != old_modes {
        let source = old_modes.iter().find(|m| m.mode_id == c.default_mode_id).or(old_modes.first()).map(|m| m.mode_id.clone()).unwrap_or_default();
        let vars: Vec<(NodeId, Variable)> = tx.doc.assets().into_iter().filter_map(|(vid, a)| match a {
            Asset::Variable(v) if v.collection_id == id => Some((vid, v.clone())),
            _ => None,
        }).collect();
        for (vid, mut v) in vars {
            let fallback = v.values_by_mode.get(&source).cloned();
            v.values_by_mode.retain(|m, _| c.modes.iter().any(|x| x.mode_id == *m));
            for m in &c.modes {
                if !v.values_by_mode.contains_key(&m.mode_id)
                    && let Some(f) = &fallback
                {
                    v.values_by_mode.insert(m.mode_id.clone(), f.clone());
                }
            }
            set_asset(tx, vid, Some(Asset::Variable(v)))?;
        }
    }
    let modes: Vec<Value> = c.modes.iter().map(|m| json!({"mode_id": m.mode_id, "name": m.name})).collect();
    set_asset(tx, id, Some(Asset::VariableCollection(c)))?;
    Ok(json!({"id": id.to_string(), "modes": modes}))
}

/// Mode-keyed values (names, ids or "*") → values by mode id, checked against the type.
fn mode_values(doc: &Document, c: &VariableCollection, t: VariableType, given: &Map<String, Value>, out: &mut BTreeMap<String, Value>) -> Result<(), ApiError> {
    for (k, v) in given {
        let v = match alias_target(doc, v)? {
            Some(a) => {
                let target = variable(doc, a).expect("checked");
                if target.resolved_type != t {
                    return Err(invalid(format!("alias to '{}' ({:?}) in a {t:?} variable", target.name, target.resolved_type)));
                }
                json!({"alias": a.to_string()})
            }
            None => assets::normalize_value(t, v).map_err(invalid)?,
        };
        if k == "*" {
            for m in &c.modes {
                out.insert(m.mode_id.clone(), v.clone());
            }
        } else {
            let m = c.mode(k).ok_or_else(|| invalid(format!("collection '{}' has no mode '{k}'", c.name)))?;
            out.insert(m.mode_id.clone(), v);
        }
    }
    Ok(())
}

/// `{"alias": "<id or name>"}` → the variable it names.
fn alias_target(doc: &Document, v: &Value) -> Result<Option<NodeId>, ApiError> {
    let Some(key) = v.as_object().and_then(|o| o.get("alias")) else { return Ok(None) };
    let key = key.as_str().ok_or_else(|| invalid("alias must be a variable id or name"))?;
    find(doc, key, "variable", |a| matches!(a, Asset::Variable(_))).map(Some)
}

pub(crate) fn set_variables(tx: &mut Tx, p: SetVariablesParams) -> Result<Value, ApiError> {
    let default_coll = match &p.collection {
        Some(c) => Some(find(tx.doc, c, "variable collection", |a| matches!(a, Asset::VariableCollection(_)))?),
        None => None,
    };
    let mut ids = vec![];
    for spec in p.variables {
        let existing = match &spec.id {
            Some(key) => Some(find(tx.doc, key, "variable", |a| matches!(a, Asset::Variable(_)))?),
            None => None,
        };
        let (id, mut v) = match existing {
            Some(id) => (id, variable(tx.doc, id).expect("found").clone()),
            None => {
                let coll = default_coll.ok_or_else(|| invalid("collection is required to create variables"))?;
                let name = spec.name.clone().ok_or_else(|| invalid("name is required to create a variable"))?;
                let t = spec.kind.ok_or_else(|| invalid(format!("type is required to create variable '{name}'")))?;
                (tx.doc.alloc_id(), Variable { name, collection_id: coll, resolved_type: t, values_by_mode: BTreeMap::new(), description: String::new() })
            }
        };
        if let Some(t) = spec.kind
            && t != v.resolved_type
        {
            return Err(invalid(format!("variable '{}' is {:?}; its type can't change", v.name, v.resolved_type)));
        }
        if let Some(n) = spec.name {
            v.name = n;
        }
        if let Some(d) = spec.description {
            v.description = d;
        }
        let c = collection(tx.doc, v.collection_id).ok_or_else(|| invalid("the variable's collection is gone"))?.clone();
        if let Some(values) = &spec.values {
            mode_values(tx.doc, &c, v.resolved_type, values, &mut v.values_by_mode)?;
        }
        // Every mode needs a value: missing ones copy the first given.
        let first = c.modes.iter().find_map(|m| v.values_by_mode.get(&m.mode_id).cloned());
        let Some(first) = first else {
            return Err(invalid(format!("variable '{}' needs values, e.g. {{\"*\": ...}} or one per mode", v.name)));
        };
        for m in &c.modes {
            v.values_by_mode.entry(m.mode_id.clone()).or_insert_with(|| first.clone());
        }
        // An alias chain must not loop back to this variable.
        for val in v.values_by_mode.values() {
            let mut cur = alias_of(val);
            let mut steps = 0;
            while let Some(a) = cur {
                if a == id || steps > 16 {
                    return Err(invalid(format!("variable '{}' would alias itself", v.name)));
                }
                steps += 1;
                cur = variable(tx.doc, a).and_then(|t| t.values_by_mode.values().find_map(alias_of));
            }
        }
        set_asset(tx, id, Some(Asset::Variable(v)))?;
        ids.push(id.to_string());
    }
    Ok(json!({"ids": ids}))
}

/// Style values taken from a layer ("from_node").
fn values_from_node(n: &Node, ty: &str) -> Map<String, Value> {
    let current = props_json(n);
    let keys: &[&str] = match ty {
        "PAINT" => &["fills"],
        "EFFECT" => &["effects"],
        _ => assets::TEXT_STYLE_KEYS,
    };
    let mut m: Map<String, Value> = keys.iter().filter_map(|k| current.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
    if let Some(f) = m.remove("fills") {
        m.insert("paints".into(), f);
    }
    m
}

pub(crate) fn set_styles(tx: &mut Tx, p: SetStylesParams) -> Result<Value, ApiError> {
    let mut ids = vec![];
    for mut spec in p.styles {
        let id_key = spec.remove("id").map(|v| v.as_str().map(String::from).ok_or_else(|| invalid("id must be a string"))).transpose()?;
        let from = spec.remove("from_node").map(|v| v.as_str().map(String::from).ok_or_else(|| invalid("from_node must be a node id"))).transpose()?;
        let existing = match &id_key {
            Some(k) => Some(find(tx.doc, k, "style", Asset::is_style)?),
            None => None,
        };
        let ty = match (spec.remove("type"), existing) {
            (Some(t), _) => t.as_str().unwrap_or_default().to_string(),
            (None, Some(id)) => style_type(tx.doc.asset(id).expect("found")).to_string(),
            (None, None) => return Err(invalid("type (PAINT, TEXT or EFFECT) is required to create a style")),
        };
        let tag = match ty.as_str() {
            "PAINT" => "PAINT_STYLE",
            "TEXT" => "TEXT_STYLE",
            "EFFECT" => "EFFECT_STYLE",
            other => return Err(invalid(format!("unknown style type '{other}' (PAINT, TEXT or EFFECT)"))),
        };
        let mut obj = match existing {
            Some(id) => {
                let a = tx.doc.asset(id).expect("found");
                if style_type(a) != ty {
                    return Err(invalid(format!("style '{}' is {}; its type can't change", a.name(), style_type(a))));
                }
                match serde_json::to_value(a).expect("serializable") {
                    Value::Object(m) => m,
                    _ => unreachable!(),
                }
            }
            None => Map::new(),
        };
        if let Some(n) = from {
            let id = tx.resolve(&n)?;
            obj.extend(values_from_node(tx.doc.node(id)?, &ty));
        }
        obj.extend(spec);
        obj.insert("type".into(), tag.into());
        if !obj.contains_key("name") {
            return Err(invalid("name is required to create a style"));
        }
        if tag == "PAINT_STYLE" && !obj.contains_key("paints") {
            obj.insert("paints".into(), json!([]));
        }
        if tag == "EFFECT_STYLE" && !obj.contains_key("effects") {
            obj.insert("effects".into(), json!([]));
        }
        let asset: Asset = serde_json::from_value(Value::Object(obj)).map_err(|e| invalid(format!("{ty} style: {e}")))?;
        let id = existing.unwrap_or_else(|| tx.doc.alloc_id());
        set_asset(tx, id, Some(asset))?;
        ids.push(id.to_string());
    }
    Ok(json!({"ids": ids}))
}

pub(crate) fn delete_assets(tx: &mut Tx, p: DeleteAssetsParams) -> Result<Value, ApiError> {
    let mut gone: Vec<NodeId> = vec![];
    for key in &p.ids {
        let id = find(tx.doc, key, "style or variable", |_| true)?;
        gone.push(id);
        if let Some(Asset::VariableCollection(_)) = tx.doc.asset(id) {
            gone.extend(tx.doc.assets().into_iter().filter(|(_, a)| matches!(a, Asset::Variable(v) if v.collection_id == id)).map(|(v, _)| v));
        }
    }
    gone.sort();
    gone.dedup();
    // Aliases to deleted variables become the value they had.
    let others: Vec<(NodeId, Variable)> = tx
        .doc
        .assets()
        .into_iter()
        .filter(|(id, _)| !gone.contains(id))
        .filter_map(|(id, a)| match a {
            Asset::Variable(v) if v.values_by_mode.values().any(|x| alias_of(x).is_some_and(|t| gone.contains(&t))) => Some((id, v.clone())),
            _ => None,
        })
        .collect();
    for (id, mut v) in others {
        for val in v.values_by_mode.values_mut() {
            if let Some(t) = alias_of(val).filter(|t| gone.contains(t))
                && let Some(lit) = variable_value(tx.doc, t, None, None)
            {
                *val = lit;
            }
        }
        set_asset(tx, id, Some(Asset::Variable(v)))?;
    }
    // Layers keep their current values, without the link.
    for id in tx.doc.descendants(NodeId::ROOT) {
        let p = &tx.doc.node(id)?.props;
        let mut patch = PropsPatch::default();
        let drop = |s: Option<NodeId>| s.is_some_and(|s| gone.contains(&s)).then_some(None);
        patch.fill_style_id = drop(p.fill_style_id);
        patch.stroke_style_id = drop(p.stroke_style_id);
        patch.effect_style_id = drop(p.effect_style_id);
        patch.text_style_id = drop(p.text_style_id);
        if p.bound_variables.values().any(|v| gone.contains(v)) {
            patch.bound_variables = Some(p.bound_variables.iter().filter(|(_, v)| !gone.contains(v)).map(|(k, v)| (k.clone(), *v)).collect());
        }
        let modes: BTreeMap<String, String> = p.explicit_variable_modes.iter().filter(|(c, _)| !c.parse().is_ok_and(|c: NodeId| gone.contains(&c))).map(|(k, v)| (k.clone(), v.clone())).collect();
        if modes.len() != p.explicit_variable_modes.len() {
            patch.explicit_variable_modes = Some(modes);
        }
        if !patch.is_empty() {
            tx.apply(Op::Set { id, patch: Box::new(patch) })?;
        }
    }
    for id in &gone {
        set_asset(tx, *id, None)?;
    }
    Ok(json!({"deleted": gone.len()}))
}

pub(crate) fn bind_variable(tx: &mut Tx, p: BindVariableParams) -> Result<Value, ApiError> {
    let var = match &p.variable {
        Some(key) => {
            let id = find(tx.doc, key, "variable", |a| matches!(a, Asset::Variable(_)))?;
            check_field(&p.field, variable(tx.doc, id).expect("found").resolved_type)?;
            Some(id)
        }
        None => None,
    };
    let mut updates = vec![];
    for r in &p.ids {
        let id = tx.resolve(r)?;
        let mut bound = tx.doc.node(id)?.props.bound_variables.clone();
        match var {
            Some(v) => bound.insert(p.field.clone(), v),
            None => bound.remove(&p.field),
        };
        updates.push(UpdateSpec { id: id.to_string(), props: PropsPatch { bound_variables: Some(bound), ..Default::default() } });
    }
    // Through update_nodes: inside instances it becomes an override, like any edit.
    crate::engine::run(tx, Command::UpdateNodes(UpdateNodesParams { updates }))
}
