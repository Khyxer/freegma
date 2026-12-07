//! Vector paths (Figma's `vectorPaths`): SVG path data in the layer's local
//! coordinates, plus helpers to parse and write it compactly.

use kurbo::{BezPath, PathEl, Point, Rect, Shape as _};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WindingRule {
    #[default]
    Nonzero,
    Evenodd,
}

/// One path of a vector layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorPath {
    /// SVG path data in the layer's local pixels, e.g. "M 0 0 L 100 0 L 50 80 Z". Freegma moves the
    /// layer so the path's bounding box starts at 0,0 (x/y absorb the offset).
    pub data: String,
    /// Fill rule for overlapping parts. Default NONZERO.
    #[serde(default, skip_serializing_if = "is_default")]
    pub winding_rule: WindingRule,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl VectorPath {
    pub fn new(path: &BezPath) -> Self {
        Self { data: path_to_svg(path), winding_rule: WindingRule::Nonzero }
    }

    pub fn parse(&self) -> Result<BezPath, String> {
        BezPath::from_svg(&self.data).map_err(|e| format!("invalid SVG path data '{}': {e}", short(&self.data)))
    }
}

fn short(s: &str) -> String {
    if s.len() > 40 { format!("{}…", &s[..s.floor_char_boundary(40)]) } else { s.to_string() }
}

/// Parses every path; errors name the bad one.
pub fn parse_paths(paths: &[VectorPath]) -> Result<Vec<BezPath>, String> {
    paths.iter().map(VectorPath::parse).collect()
}

/// Exact bounds of the paths' geometry (curves included), if any.
pub fn paths_bounds(paths: &[BezPath]) -> Option<Rect> {
    paths.iter().filter(|p| p.elements().len() > 1).map(|p| p.bounding_box()).reduce(|a, b| a.union(b))
}

/// Whether a path has any subpath that isn't closed (strokes on it can't be inside/outside).
pub fn has_open_subpath(path: &BezPath) -> bool {
    let mut open = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if open {
                    return true;
                }
                open = false;
            }
            PathEl::ClosePath => open = false,
            _ => open = true,
        }
    }
    open
}

fn num(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0 + 0.0;
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r:.3}").trim_end_matches('0').to_string() }
}

fn pt(p: Point) -> String {
    format!("{} {}", num(p.x), num(p.y))
}

/// Compact absolute SVG path data, coordinates rounded to 0.001 px.
pub fn path_to_svg(path: &BezPath) -> String {
    let mut out: Vec<String> = Vec::new();
    for el in path.elements() {
        out.push(match el {
            PathEl::MoveTo(p) => format!("M {}", pt(*p)),
            PathEl::LineTo(p) => format!("L {}", pt(*p)),
            PathEl::QuadTo(a, p) => format!("Q {} {}", pt(*a), pt(*p)),
            PathEl::CurveTo(a, b, p) => format!("C {} {} {}", pt(*a), pt(*b), pt(*p)),
            PathEl::ClosePath => "Z".into(),
        });
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bounds_and_write() {
        let p = VectorPath { data: "M10 10 h 100 v 50 Z m 0 100 l 5 5".into(), winding_rule: WindingRule::Nonzero };
        let path = p.parse().unwrap();
        assert_eq!(paths_bounds(std::slice::from_ref(&path)), Some(Rect::new(10.0, 10.0, 110.0, 115.0)));
        assert!(has_open_subpath(&path));
        assert_eq!(path_to_svg(&path), "M 10 10 L 110 10 L 110 60 Z M 10 110 L 15 115");
        assert!(VectorPath { data: "M 0 0 X".into(), winding_rule: WindingRule::Nonzero }.parse().is_err());
        let closed = BezPath::from_svg("M0 0 L 1 0 L 1 1 Z").unwrap();
        assert!(!has_open_subpath(&closed));
        assert_eq!(num(1.0 / 3.0), "0.333");
    }
}
