//! Shrinks the JSON schemas sent in `tools/list`. Agents read every byte of
//! them on each session, so anything that doesn't change what a valid call
//! looks like is rewritten into a shorter, equivalent form:
//!
//! - drops `$schema`, string `title`s and number `format`s ("double", "uint32"…);
//! - drops integer bounds that only restate the Rust type (`maximum: 65535`, `minimum: 0`);
//! - `"type": ["number", "null"]` → `"type": "number"` and `anyOf: [X, {"type": "null"}]` → `X`
//!   (null still works where a description says it means "automatic");
//! - a `oneOf` of string constants with their own descriptions becomes one `enum`
//!   whose description lists the values ("A: does this. B: does that.");
//! - `"type": "string"` next to `enum`/`const` is implied and dropped;
//! - `$defs` referenced only once are inlined at their single use.
//!
//! Keys of `properties`/`$defs` maps are names, never keywords, so they are never touched.

use serde_json::{Map, Value};
use std::collections::HashMap;

pub fn compact(root: &mut Value) {
    simplify(root);
    inline_single_use(root);
}

/// Integer limits schemars derives from Rust integer types.
const TYPE_BOUNDS: [f64; 6] = [255.0, 65535.0, 4294967295.0, 18446744073709551615.0, 2147483647.0, 9223372036854775807.0];

fn is_null_type(v: &Value) -> bool {
    v.as_object().is_some_and(|o| o.len() == 1 && o.get("type") == Some(&Value::from("null")))
}

/// `{"const": "X", "description"?}` or `{"enum": ["X", …], "description"?}` (type already dropped).
fn is_string_choice(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    let only_known = o.keys().all(|k| matches!(k.as_str(), "const" | "enum" | "description" | "type"));
    let typed_ok = o.get("type").is_none_or(|t| t == "string");
    let values_ok = match (o.get("const"), o.get("enum")) {
        (Some(c), None) => c.is_string(),
        (None, Some(Value::Array(e))) => e.iter().all(Value::is_string),
        _ => false,
    };
    only_known && typed_ok && values_ok
}

fn sentence(s: &str) -> String {
    let s = s.trim().replace('\n', " ");
    if s.ends_with(['.', '!', '?', ')']) { s } else { format!("{s}.") }
}

fn simplify(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, child) in o.iter_mut() {
                match (k.as_str(), child) {
                    ("properties" | "$defs" | "definitions", Value::Object(map)) => map.values_mut().for_each(simplify),
                    ("enum" | "const" | "default" | "examples" | "required", _) => {}
                    (_, child) => simplify(child),
                }
            }
            simplify_object(o);
        }
        Value::Array(a) => a.iter_mut().for_each(simplify),
        _ => {}
    }
}

fn simplify_object(o: &mut Map<String, Value>) {
    o.remove("$schema");
    if o.get("title").is_some_and(Value::is_string) {
        o.remove("title");
    }
    if o.get("format").and_then(Value::as_str).is_some_and(|f| !matches!(f, "uri" | "date-time")) {
        o.remove("format");
    }
    let integer = match o.get("type") {
        Some(Value::String(t)) => t == "integer",
        Some(Value::Array(t)) => t.iter().any(|t| t == "integer"),
        _ => false,
    };
    if integer {
        if o.get("maximum").and_then(Value::as_f64).is_some_and(|m| TYPE_BOUNDS.contains(&m)) {
            o.remove("maximum");
        }
        if o.get("minimum").and_then(Value::as_f64) == Some(0.0) {
            o.remove("minimum");
        }
    }
    // ["T", "null"] → "T"
    if let Some(Value::Array(t)) = o.get("type")
        && t.len() == 2
        && let Some(other) = t.iter().find(|x| *x != "null")
        && t.iter().any(|x| x == "null")
    {
        let other = other.clone();
        o.insert("type".into(), other);
    }
    // anyOf/oneOf [X, null] → X (merged; the outer keys win)
    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(a)) = o.get(key)
            && a.len() == 2
            && a.iter().any(is_null_type)
            && let Some(x) = a.iter().find(|s| !is_null_type(s)).cloned()
        {
            o.remove(key);
            if let Value::Object(xo) = x {
                for (k, v) in xo {
                    if k == "description" {
                        if let Some(Value::String(outer)) = o.get("description") {
                            let joined = format!("{} {}", sentence(outer), v.as_str().unwrap_or(""));
                            o.insert(k, Value::String(joined.trim().to_string()));
                            continue;
                        }
                    }
                    o.entry(k).or_insert(v);
                }
            }
        }
    }
    // oneOf of described string constants → one enum
    for key in ["oneOf", "anyOf"] {
        if let Some(Value::Array(a)) = o.get(key)
            && !a.is_empty()
            && a.iter().all(is_string_choice)
        {
            let mut values = vec![];
            let mut notes = vec![];
            for s in a {
                let so = s.as_object().expect("checked");
                let desc = so.get("description").and_then(Value::as_str);
                if let Some(c) = so.get("const") {
                    values.push(c.clone());
                    if let Some(d) = desc {
                        notes.push(format!("{}: {}", c.as_str().unwrap_or_default(), sentence(d)));
                    }
                } else if let Some(Value::Array(e)) = so.get("enum") {
                    values.extend(e.iter().cloned());
                    if let Some(d) = desc {
                        notes.push(sentence(d));
                    }
                }
            }
            o.remove(key);
            o.insert("enum".into(), Value::Array(values));
            if !notes.is_empty() {
                let mut parts: Vec<String> = o.get("description").and_then(Value::as_str).map(sentence).into_iter().collect();
                parts.extend(notes);
                o.insert("description".into(), Value::String(parts.join(" ")));
            }
        }
    }
    if (o.contains_key("enum") || o.contains_key("const")) && o.get("type") == Some(&Value::from("string")) {
        o.remove("type");
    }
}

const DEFS: &str = "#/$defs/";

fn count_refs(v: &Value, counts: &mut HashMap<String, usize>) {
    match v {
        Value::Object(o) => {
            if let Some(name) = o.get("$ref").and_then(Value::as_str).and_then(|r| r.strip_prefix(DEFS)) {
                *counts.entry(name.to_string()).or_default() += 1;
            }
            o.values().for_each(|c| count_refs(c, counts));
        }
        Value::Array(a) => a.iter().for_each(|c| count_refs(c, counts)),
        _ => {}
    }
}

/// Replaces the object `{"$ref": target, …}` with `body` (site keys win, descriptions join).
fn replace_ref(v: &mut Value, target: &str, body: &Value) -> bool {
    match v {
        Value::Object(o) => {
            if o.get("$ref").and_then(Value::as_str) == Some(target) {
                let mut new = body.as_object().cloned().unwrap_or_default();
                for (k, val) in o.iter() {
                    if k == "$ref" {
                        continue;
                    }
                    if k == "description"
                        && let (Some(site), Some(Value::String(def))) = (val.as_str(), new.get("description"))
                    {
                        let joined = format!("{} {}", sentence(site), def);
                        new.insert(k.clone(), Value::String(joined));
                        continue;
                    }
                    new.insert(k.clone(), val.clone());
                }
                *o = new;
                return true;
            }
            o.values_mut().any(|c| replace_ref(c, target, body))
        }
        Value::Array(a) => a.iter_mut().any(|c| replace_ref(c, target, body)),
        _ => false,
    }
}

fn inline_single_use(root: &mut Value) {
    let mut counts = HashMap::new();
    count_refs(root, &mut counts);
    let Some(Value::Object(defs)) = root.get("$defs") else { return };
    let single: Vec<String> = defs
        .iter()
        .filter(|(name, body)| {
            let mut own = HashMap::new();
            count_refs(body, &mut own);
            counts.get(*name) == Some(&1) && !own.contains_key(*name)
        })
        .map(|(n, _)| n.clone())
        .collect();
    for name in single {
        let Some(body) = root.get_mut("$defs").and_then(Value::as_object_mut).and_then(|d| d.remove(&name)) else { continue };
        replace_ref(root, &format!("{DEFS}{name}"), &body);
    }
    if root.get("$defs").and_then(Value::as_object).is_some_and(Map::is_empty)
        && let Value::Object(o) = root
    {
        o.remove("$defs");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nullable_types_and_bounds() {
        let mut s = json!({"type": "object", "properties": {
            "w": {"type": ["number", "null"], "format": "double", "title": "W"},
            "n": {"type": ["integer", "null"], "minimum": 0, "maximum": 65535},
            "title": {"type": "string"},
        }});
        compact(&mut s);
        assert_eq!(s, json!({"type": "object", "properties": {"w": {"type": "number"}, "n": {"type": "integer"}, "title": {"type": "string"}}}));
    }

    #[test]
    fn described_constants_become_one_enum_and_single_defs_inline() {
        let mut s = json!({
            "type": "object",
            "properties": {
                "op": {"description": "How shapes combine", "anyOf": [{"$ref": "#/$defs/Op"}, {"type": "null"}]},
                "a": {"$ref": "#/$defs/Twice"},
                "b": {"$ref": "#/$defs/Twice"},
            },
            "$defs": {
                "Op": {"oneOf": [
                    {"type": "string", "enum": ["A", "B"]},
                    {"description": "Only overlap", "type": "string", "const": "C"},
                ]},
                "Twice": {"type": "string", "enum": ["X", "Y"]},
            },
        });
        compact(&mut s);
        assert_eq!(s["properties"]["op"], json!({"description": "How shapes combine. C: Only overlap.", "enum": ["A", "B", "C"]}));
        assert_eq!(s["properties"]["a"], json!({"$ref": "#/$defs/Twice"}));
        assert_eq!(s["$defs"], json!({"Twice": {"enum": ["X", "Y"]}}));
    }

    #[test]
    fn recursive_defs_stay() {
        let mut s = json!({"type": "object", "properties": {"n": {"$ref": "#/$defs/Node"}},
            "$defs": {"Node": {"type": "object", "properties": {"children": {"type": "array", "items": {"$ref": "#/$defs/Node"}}}}}});
        let before = s.clone();
        compact(&mut s);
        assert_eq!(s, before);
    }

    #[test]
    fn enum_values_are_never_rewritten() {
        let mut s = json!({"enum": ["title", "format"], "type": "string", "default": {"title": "x"}});
        compact(&mut s);
        assert_eq!(s, json!({"enum": ["title", "format"], "default": {"title": "x"}}));
    }
}
