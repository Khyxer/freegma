//! Mixed text styles: style overrides for character ranges of a TEXT layer
//! (like Figma's styled text segments). Ranges are in characters (Unicode
//! scalar values), end exclusive, sorted and non-overlapping. Anything a
//! range doesn't set comes from the layer's own properties.

use crate::{Paint, Props};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TextDecoration {
    #[default]
    None,
    Underline,
    Strikethrough,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TextCase {
    #[default]
    Original,
    Upper,
    Lower,
    /// First letter of each word in upper case.
    Title,
}

/// Style properties that can differ inside one text layer. Unset = the layer's value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    /// Pixels; `null` = automatic (unset = the layer's value).
    #[serde(default, deserialize_with = "present_option", skip_serializing_if = "Option::is_none")]
    pub line_height: Option<Option<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_decoration: Option<TextDecoration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_case: Option<TextCase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fills: Option<Vec<Paint>>,
}

/// A present field (even `null`) is `Some`: `null` line height = automatic.
fn present_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<f64>>, D::Error> {
    Option::<f64>::deserialize(d).map(Some)
}

/// Visits each field of a [`TextStyle`] together with the matching layer property.
macro_rules! style_fields {
    ($m:ident) => {
        $m!(font_family, font_size, font_weight, italic, letter_spacing, line_height, text_decoration, text_case, fills)
    };
}

impl TextStyle {
    pub fn is_empty(&self) -> bool {
        *self == TextStyle::default()
    }

    /// Fields set in `other` replace ours.
    pub fn merge(&mut self, other: &TextStyle) {
        macro_rules! m {
            ($($f:ident),*) => {{ $( if other.$f.is_some() { self.$f = other.$f.clone(); } )* }};
        }
        style_fields!(m);
    }

    /// Drops fields equal to the layer's own values.
    pub fn without_base(mut self, base: &Props) -> TextStyle {
        macro_rules! m {
            ($($f:ident),*) => {{ $( if self.$f.as_ref() == Some(&base.$f) { self.$f = None; } )* }};
        }
        style_fields!(m);
        self
    }

    /// Drops fields set in `other`.
    pub fn without(mut self, other: &TextStyle) -> TextStyle {
        macro_rules! m {
            ($($f:ident),*) => {{ $( if other.$f.is_some() { self.$f = None; } )* }};
        }
        style_fields!(m);
        self
    }

    /// The layer's properties with this style applied on top.
    pub fn resolve(&self, base: &Props) -> Props {
        let mut p = base.clone();
        macro_rules! m {
            ($($f:ident),*) => {{ $( if let Some(v) = &self.$f { p.$f = v.clone(); } )* }};
        }
        style_fields!(m);
        p
    }

    /// The style fields of `p`, all set.
    pub fn of(p: &Props) -> TextStyle {
        macro_rules! m {
            ($($f:ident),*) => { TextStyle { $( $f: Some(p.$f.clone()), )* } };
        }
        style_fields!(m)
    }

    /// Fields with the same value in both (others unset): the common style
    /// of a selection; unset fields are "Mixed".
    pub fn common(&self, other: &TextStyle) -> TextStyle {
        let mut out = TextStyle::default();
        macro_rules! m {
            ($($f:ident),*) => {{ $( if self.$f == other.$f { out.$f = self.$f.clone(); } )* }};
        }
        style_fields!(m);
        out
    }
}

/// Compact schema (agents know these properties from create_nodes).
fn style_properties() -> serde_json::Value {
    serde_json::json!({
        "font_family": {"type": "string"},
        "font_size": {"type": "number"},
        "font_weight": {"type": "integer"},
        "italic": {"type": "boolean"},
        "letter_spacing": {"type": "number"},
        "line_height": {"type": ["number", "null"]},
        "text_decoration": {"enum": ["NONE", "UNDERLINE", "STRIKETHROUGH"]},
        "text_case": {"enum": ["ORIGINAL", "UPPER", "LOWER", "TITLE"]},
        "fills": {"type": "array", "description": "Paints, like a layer's fills, e.g. [\"#FF0000\"]"}
    })
}

impl JsonSchema for TextStyle {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TextStyle".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "object", "properties": style_properties(), "additionalProperties": false})
    }
}

impl JsonSchema for TextStyleRange {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TextStyleRange".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut props = style_properties();
        props["start"] = serde_json::json!({"type": "integer"});
        props["end"] = serde_json::json!({"type": "integer"});
        schemars::json_schema!({"type": "object", "properties": props, "required": ["start", "end"]})
    }
}

/// Style overrides for the characters `start..end`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextStyleRange {
    pub start: usize,
    pub end: usize,
    #[serde(flatten)]
    pub style: TextStyle,
}

/// Elementary segments covering `0..len`: (start, end, override style).
fn segments(ranges: &[TextStyleRange], len: usize, cuts: &[usize]) -> Vec<(usize, usize, TextStyle)> {
    let mut bounds: Vec<usize> = vec![0, len];
    for r in ranges {
        bounds.push(r.start.min(len));
        bounds.push(r.end.min(len));
    }
    bounds.extend(cuts.iter().map(|c| (*c).min(len)));
    bounds.sort_unstable();
    bounds.dedup();
    bounds
        .windows(2)
        .map(|w| {
            let style = ranges.iter().filter(|r| r.start <= w[0] && r.end >= w[1]).fold(TextStyle::default(), |mut s, r| {
                s.merge(&r.style);
                s
            });
            (w[0], w[1], style)
        })
        .collect()
}

/// Rebuilds ranges from segments: drops values equal to the base, empty
/// styles and empty ranges, and merges neighbors with the same style.
fn rebuild(segs: Vec<(usize, usize, TextStyle)>, base: &Props) -> Vec<TextStyleRange> {
    let mut out: Vec<TextStyleRange> = Vec::new();
    for (start, end, style) in segs {
        let style = style.without_base(base);
        if start >= end || style.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end == start && last.style == style => last.end = end,
            _ => out.push(TextStyleRange { start, end, style }),
        }
    }
    out
}

/// Valid ranges for `base` (its characters and properties): clamped,
/// sorted, non-overlapping (later ranges win), minimal.
pub fn normalize(ranges: &[TextStyleRange], base: &Props) -> Vec<TextStyleRange> {
    let len = base.characters.chars().count();
    let mut segs = segments(&[], len, &ranges.iter().flat_map(|r| [r.start, r.end]).collect::<Vec<_>>());
    for seg in &mut segs {
        for r in ranges.iter().filter(|r| r.start <= seg.0 && r.end >= seg.1) {
            seg.2.merge(&r.style);
        }
    }
    rebuild(segs, base)
}

/// Applies `style` to the characters `start..end`.
pub fn set_range_style(base: &Props, start: usize, end: usize, style: &TextStyle) -> Vec<TextStyleRange> {
    let len = base.characters.chars().count();
    let mut segs = segments(&base.text_style_ranges, len, &[start, end]);
    for seg in &mut segs {
        if seg.0 >= start && seg.1 <= end {
            seg.2.merge(style);
        }
    }
    rebuild(segs, base)
}

/// Style of the characters `start..end`: fields shared by all of them
/// (unset = mixed). An empty range reads the character before it.
pub fn range_style(base: &Props, start: usize, end: usize) -> TextStyle {
    let len = base.characters.chars().count();
    let (start, end) = if start >= end { (start.saturating_sub(1), start.max(1)) } else { (start, end) };
    let (start, end) = (start.min(len), end.min(len));
    let segs = segments(&base.text_style_ranges, len, &[start, end]);
    let mut it = segs.iter().filter(|s| s.0 >= start && s.1 <= end && s.0 < s.1).map(|s| TextStyle::of(&s.2.resolve(base)));
    let Some(first) = it.next() else { return TextStyle::of(base) };
    it.fold(first, |acc, s| acc.common(&s))
}

/// For each character of `new`, the index of the same character in `old`
/// (None = inserted). Common prefix/suffix, then an LCS of the middle when
/// it is small enough (otherwise the middle counts as replaced).
fn char_matches(o: &[char], n: &[char]) -> Vec<Option<usize>> {
    let p = o.iter().zip(n).take_while(|(a, b)| a == b).count();
    let max_s = o.len().min(n.len()) - p;
    let s = o.iter().rev().zip(n.iter().rev()).take(max_s).take_while(|(a, b)| a == b).count();
    let mut out: Vec<Option<usize>> = vec![None; n.len()];
    for (i, m) in out.iter_mut().enumerate().take(p) {
        *m = Some(i);
    }
    for k in 0..s {
        out[n.len() - 1 - k] = Some(o.len() - 1 - k);
    }
    let (mo, mn) = (&o[p..o.len() - s], &n[p..n.len() - s]);
    if !mo.is_empty() && !mn.is_empty() && mo.len() * mn.len() <= 4_000_000 {
        // lcs[i][j] = LCS length of mo[i..] and mn[j..].
        let w = mn.len() + 1;
        let mut lcs = vec![0u32; (mo.len() + 1) * w];
        for i in (0..mo.len()).rev() {
            for j in (0..mn.len()).rev() {
                lcs[i * w + j] = if mo[i] == mn[j] { lcs[(i + 1) * w + j + 1] + 1 } else { lcs[(i + 1) * w + j].max(lcs[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < mo.len() && j < mn.len() {
            if mo[i] == mn[j] {
                out[p + j] = Some(p + i);
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    out
}

/// Moves the ranges to follow a change of the text from `old` to `new`:
/// kept characters keep their style; inserted text takes the style of the
/// character before it (or after it, at the start), like typing in Figma.
pub fn adjust_for_edit(ranges: &[TextStyleRange], old: &str, new: &str) -> Vec<TextStyleRange> {
    if ranges.is_empty() || old == new {
        return ranges.to_vec();
    }
    let o: Vec<char> = old.chars().collect();
    let n: Vec<char> = new.chars().collect();
    let range_of = |i: usize| ranges.iter().rposition(|r| r.start <= i && i < r.end);
    let matches = char_matches(&o, &n);
    // Style (range index) of each new character; None = the layer's style.
    let mut styles: Vec<Option<Option<usize>>> = matches.iter().map(|m| m.map(range_of)).collect();
    let mut prev: Option<Option<usize>> = None;
    for s in styles.iter_mut() {
        match s {
            Some(v) => prev = Some(*v),
            None => *s = prev,
        }
    }
    // Leading inserted text: the style of what follows.
    let first = styles.iter().flatten().next().copied().or_else(|| o.first().map(|_| range_of(0)));
    let styles: Vec<Option<usize>> = styles.into_iter().map(|s| s.or(first).flatten()).collect();
    let mut out: Vec<TextStyleRange> = Vec::new();
    for (i, s) in styles.iter().enumerate() {
        let Some(k) = s else { continue };
        match out.last_mut() {
            Some(last) if last.end == i && last.style == ranges[*k].style => last.end = i + 1,
            _ => out.push(TextStyleRange { start: i, end: i + 1, style: ranges[*k].style.clone() }),
        }
    }
    out
}

/// Character index → byte offset in `s` (clamped to the end).
pub fn char_to_byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map_or(s.len(), |(b, _)| b)
}

/// Byte offset → character index in `s`.
pub fn byte_to_char(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

/// Applies a text case to `s`, keeping every character's byte length (so
/// offsets into the original text stay valid); `at_word_start` tells
/// whether the first character starts a word.
pub fn apply_case(s: &str, case: TextCase, mut at_word_start: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let up = match case {
            TextCase::Original => None,
            TextCase::Upper => Some(true),
            TextCase::Lower => Some(false),
            TextCase::Title => Some(at_word_start),
        };
        let mapped = match up {
            Some(true) => single(c.to_uppercase()),
            Some(false) if case == TextCase::Lower => single(c.to_lowercase()),
            _ => None,
        };
        out.push(mapped.filter(|m| m.len_utf8() == c.len_utf8()).unwrap_or(c));
        at_word_start = c.is_whitespace();
    }
    out
}

fn single(mut it: impl Iterator<Item = char>) -> Option<char> {
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeKind;

    fn text(s: &str) -> Props {
        Props { characters: s.into(), ..NodeKind::Text.default_props() }
    }

    fn bold() -> TextStyle {
        TextStyle { font_weight: Some(700), ..Default::default() }
    }

    fn r(start: usize, end: usize, style: TextStyle) -> TextStyleRange {
        TextStyleRange { start, end, style }
    }

    #[test]
    fn set_range_splits_merges_and_drops_base_values() {
        let mut p = text("Hello world");
        p.text_style_ranges = set_range_style(&p, 0, 5, &bold());
        assert_eq!(p.text_style_ranges, vec![r(0, 5, bold())]);
        // Overlapping bold extends the same range.
        p.text_style_ranges = set_range_style(&p, 3, 8, &bold());
        assert_eq!(p.text_style_ranges, vec![r(0, 8, bold())]);
        // Italic in the middle splits it.
        let it = TextStyle { italic: Some(true), ..Default::default() };
        p.text_style_ranges = set_range_style(&p, 2, 4, &it);
        let both = TextStyle { font_weight: Some(700), italic: Some(true), ..Default::default() };
        assert_eq!(p.text_style_ranges, vec![r(0, 2, bold()), r(2, 4, both), r(4, 8, bold())]);
        // Back to the layer's weight removes the overrides.
        p.text_style_ranges = set_range_style(&p, 0, 11, &TextStyle { font_weight: Some(400), italic: Some(false), ..Default::default() });
        assert!(p.text_style_ranges.is_empty());
    }

    #[test]
    fn range_style_reports_mixed() {
        let mut p = text("Hello world");
        p.text_style_ranges = vec![r(0, 5, bold())];
        assert_eq!(range_style(&p, 0, 5).font_weight, Some(700));
        assert_eq!(range_style(&p, 0, 8).font_weight, None);
        assert_eq!(range_style(&p, 0, 8).font_size, Some(16.0));
        // Caret right after "Hello" reads the bold style.
        assert_eq!(range_style(&p, 5, 5).font_weight, Some(700));
    }

    #[test]
    fn edits_move_ranges() {
        let ranges = vec![r(6, 11, bold())]; // "world"
        // Insert before: shifts.
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "Oh, Hello world"), vec![r(10, 15, bold())]);
        // Type at the end of the bold word: the new text is bold too.
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "Hello worlds"), vec![r(6, 12, bold())]);
        // Type right before it: not bold.
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "Hello Xworld"), vec![r(7, 12, bold())]);
        // Delete inside.
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "Hello wd"), vec![r(6, 8, bold())]);
        // Delete all of it.
        assert!(adjust_for_edit(&ranges, "Hello world", "Hello ").is_empty());
        // At the start, inserted text takes the style of what follows.
        assert_eq!(adjust_for_edit(&[r(0, 5, bold())], "Hello", "XHello"), vec![r(0, 6, bold())]);
        // Replace a selection that spans the boundary.
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "HelloXorld"), vec![r(6, 10, bold())]);
        // Changes at both ends (agents often rewrite the whole text).
        assert_eq!(adjust_for_edit(&ranges, "Hello world", "Oh, Hello world!"), vec![r(10, 16, bold())]);
        // A whole new text with nothing in common loses the ranges' positions but stays valid.
        assert_eq!(adjust_for_edit(&[r(0, 2, bold())], "ab", "xyz"), vec![r(0, 3, bold())]);
    }

    #[test]
    fn normalize_clamps_and_resolves_overlaps() {
        let p = text("abcdef");
        let it = TextStyle { italic: Some(true), ..Default::default() };
        let out = normalize(&[r(4, 99, bold()), r(0, 5, it.clone()), r(2, 2, bold())], &p);
        let both = TextStyle { font_weight: Some(700), italic: Some(true), ..Default::default() };
        assert_eq!(out, vec![r(0, 4, it), r(4, 5, both), r(5, 6, bold())]);
    }

    #[test]
    fn case_keeps_byte_offsets() {
        assert_eq!(apply_case("hola señor ß", TextCase::Upper, true), "HOLA SEÑOR ß");
        assert_eq!(apply_case("hola mundo", TextCase::Title, true), "Hola Mundo");
        assert_eq!(apply_case("HOLA", TextCase::Lower, true), "hola");
    }
}
