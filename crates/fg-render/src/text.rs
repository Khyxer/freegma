//! Text layout (Parley) shared by measuring and drawing, so a text box's
//! auto-size always matches what is rendered.

use fg_model::text_style::{apply_case, char_to_byte};
use fg_model::{Props, TextAlign, TextAutoResize, TextCase, TextDecoration};
use parley::{
    Alignment, AlignmentOptions, BreakReason, FontContext, IndentOptions, FontStyle, FontWeight, Layout, LayoutContext, LineHeight, StyleProperty,
};
use serde::Serialize;
use std::cell::RefCell;
use std::sync::OnceLock;

struct TextEngine {
    fonts: FontContext,
    layouts: LayoutContext<u32>,
}

/// Bundled fonts (Inter, SIL OFL 1.1 — see assets/fonts/LICENSE-Inter.txt),
/// so the default text looks the same on every machine and in headless renders.
const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/InterVariable.ttf"),
    include_bytes!("../../../assets/fonts/InterVariable-Italic.ttf"),
];

fn new_engine() -> TextEngine {
    let mut fonts = FontContext::new();
    for data in BUNDLED_FONTS {
        // The variable font's family is "Inter Variable"; expose it as "Inter".
        let info = parley::fontique::FontInfoOverride { family_name: Some("Inter"), ..Default::default() };
        fonts.collection.register_fonts(parley::fontique::Blob::new(std::sync::Arc::new(*data)), Some(info));
    }
    TextEngine { fonts, layouts: LayoutContext::new() }
}

thread_local! {
    static ENGINE: RefCell<TextEngine> = RefCell::new(new_engine());
}

/// A font family available for text: bundled (Inter) or installed on the system.
#[derive(Clone, Debug, Serialize)]
pub struct FontFamily {
    pub family: String,
    /// Weights that can be used (100..900); variable fonts list every
    /// standard weight inside their range.
    pub weights: Vec<u16>,
    /// Whether an italic style exists (otherwise italic is synthesized).
    pub italic: bool,
}

/// Every font family Freegma can use, sorted by name (scanned once).
pub fn list_fonts() -> &'static [FontFamily] {
    static FONTS: OnceLock<Vec<FontFamily>> = OnceLock::new();
    FONTS.get_or_init(|| {
        ENGINE.with_borrow_mut(|e| {
            let coll = &mut e.fonts.collection;
            let names: Vec<String> = coll.family_names().map(String::from).collect();
            let mut out: Vec<FontFamily> = names
                .into_iter()
                .filter(|n| !n.starts_with('.'))
                .filter_map(|name| {
                    let fam = coll.family_by_name(&name)?;
                    let mut weights = std::collections::BTreeSet::new();
                    let mut italic = false;
                    for f in fam.fonts() {
                        italic |= f.style() != parley::fontique::FontStyle::Normal || f.has_italic_axis() || f.has_slant_axis();
                        let axis = f.axes().iter().find(|a| a.tag.to_be_bytes() == *b"wght");
                        match axis {
                            Some(a) => weights.extend((1..=9).map(|w| w * 100).filter(|w| (*w as f32) >= a.min && (*w as f32) <= a.max)),
                            None => {
                                weights.insert(((f.weight().value() / 100.0).round() * 100.0).clamp(100.0, 900.0) as u16);
                            }
                        }
                    }
                    (!weights.is_empty()).then(|| FontFamily { family: fam.name().to_string(), weights: weights.into_iter().collect(), italic })
                })
                .collect();
            out.sort_by_key(|f| f.family.to_lowercase());
            out.dedup_by(|a, b| a.family == b.family);
            out
        })
    })
}

/// Whether `family` is installed (or bundled). Text in a missing family is
/// drawn with a fallback font, like Figma's "missing font".
pub fn has_font(family: &str) -> bool {
    list_fonts().iter().any(|f| f.family.eq_ignore_ascii_case(family))
}

/// Laid-out text. The brush tells which paints a glyph uses: 0 = the
/// layer's fills, `i + 1` = the fills of `text_style_ranges[i]`.
pub type TextLayout = Layout<u32>;

fn family_list(name: &str) -> String {
    format!("\"{}\", sans-serif", name.replace('"', ""))
}

/// Text as drawn: `characters` with each character's text case applied
/// (byte offsets are kept, see `apply_case`).
fn display_text(p: &Props) -> String {
    let ranges = &p.text_style_ranges;
    if p.text_case == TextCase::Original && ranges.iter().all(|r| r.style.text_case.is_none()) {
        return p.characters.clone();
    }
    let mut out = String::with_capacity(p.characters.len());
    let mut word_start = true;
    let mut buf = [0u8; 4];
    for (i, c) in p.characters.chars().enumerate() {
        let case = ranges.iter().find(|r| r.start <= i && i < r.end).and_then(|r| r.style.text_case).unwrap_or(p.text_case);
        out.push_str(&apply_case(c.encode_utf8(&mut buf), case, word_start));
        word_start = c.is_whitespace();
    }
    out
}

fn decoration(b: &mut parley::RangedBuilder<'_, u32>, d: TextDecoration, range: Option<std::ops::Range<usize>>) {
    let (u, s) = (d == TextDecoration::Underline, d == TextDecoration::Strikethrough);
    match range {
        None => {
            b.push_default(StyleProperty::Underline(u));
            b.push_default(StyleProperty::Strikethrough(s));
        }
        Some(r) => {
            b.push(StyleProperty::Underline(u), r.clone());
            b.push(StyleProperty::Strikethrough(s), r);
        }
    }
}

/// Lays out a text node's content (with its mixed styles). Wrapping width
/// depends on `text_auto_resize`: none for WIDTH_AND_HEIGHT, the box width otherwise.
pub fn layout(p: &Props) -> TextLayout {
    let text = display_text(p);
    ENGINE.with_borrow_mut(|e| {
        let TextEngine { fonts, layouts } = e;
        let family = family_list(&p.font_family);
        let mut b = layouts.ranged_builder(fonts, &text, 1.0, true);
        b.push_default(StyleProperty::FontFamily(family.as_str().into()));
        b.push_default(StyleProperty::FontSize(p.font_size as f32));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(p.font_weight as f32)));
        if p.italic {
            b.push_default(StyleProperty::FontStyle(FontStyle::Italic));
        }
        b.push_default(StyleProperty::LetterSpacing(p.letter_spacing as f32));
        b.push_default(StyleProperty::LineHeight(match p.line_height {
            Some(h) => LineHeight::Absolute(h as f32),
            None => LineHeight::MetricsRelative(1.0),
        }));
        b.push_default(StyleProperty::Brush(0));
        decoration(&mut b, p.text_decoration, None);
        let families: Vec<Option<String>> = p.text_style_ranges.iter().map(|r| r.style.font_family.as_deref().map(family_list)).collect();
        for (i, r) in p.text_style_ranges.iter().enumerate() {
            let range = char_to_byte(&text, r.start)..char_to_byte(&text, r.end);
            if range.is_empty() {
                continue;
            }
            let st = &r.style;
            if let Some(f) = &families[i] {
                b.push(StyleProperty::FontFamily(f.as_str().into()), range.clone());
            }
            if let Some(v) = st.font_size {
                b.push(StyleProperty::FontSize(v as f32), range.clone());
            }
            if let Some(v) = st.font_weight {
                b.push(StyleProperty::FontWeight(FontWeight::new(v as f32)), range.clone());
            }
            if let Some(v) = st.italic {
                b.push(StyleProperty::FontStyle(if v { FontStyle::Italic } else { FontStyle::Normal }), range.clone());
            }
            if let Some(v) = st.letter_spacing {
                b.push(StyleProperty::LetterSpacing(v as f32), range.clone());
            }
            if let Some(v) = st.line_height {
                b.push(StyleProperty::LineHeight(match v {
                    Some(h) => LineHeight::Absolute(h as f32),
                    None => LineHeight::MetricsRelative(1.0),
                }), range.clone());
            }
            if let Some(d) = st.text_decoration {
                decoration(&mut b, d, Some(range.clone()));
            }
            if st.fills.is_some() {
                b.push(StyleProperty::Brush(i as u32 + 1), range.clone());
            }
        }
        let mut layout = b.build(&text);
        let max = match p.text_auto_resize {
            TextAutoResize::WidthAndHeight => None,
            TextAutoResize::Height | TextAutoResize::None => Some(p.width.max(1.0) as f32),
        };
        let align = match p.text_align {
            TextAlign::Left => Alignment::Left,
            TextAlign::Center => Alignment::Center,
            TextAlign::Right => Alignment::Right,
        };
        // Alignment and indent are applied while breaking lines, so they must be set first.
        layout.set_alignment(align, AlignmentOptions::default());
        if p.paragraph_indent != 0.0 {
            layout.set_text_indent(p.paragraph_indent as f32, IndentOptions { each_line: true, hanging: false });
        }
        layout.break_all_lines(max);
        layout
    })
}

/// Paragraph spacing, which Parley doesn't do: every line is drawn moved
/// down by the spacing of the paragraphs before it. Positions in the Parley
/// layout ("layout y") and as drawn ("display y") convert through this.
pub struct LineShifts {
    /// Per line: (top, bottom) in layout y, and its shift.
    lines: Vec<(f32, f32, f32)>,
}

impl LineShifts {
    pub fn new(l: &TextLayout, spacing: f64) -> Self {
        let mut shift = 0.0;
        let mut lines = Vec::new();
        for line in l.lines() {
            let m = line.metrics();
            lines.push((m.block_min_coord, m.block_max_coord, shift));
            if line.break_reason() == BreakReason::Explicit {
                shift += spacing as f32;
            }
        }
        Self { lines }
    }

    pub fn of(p: &Props, l: &TextLayout) -> Self {
        Self::new(l, p.paragraph_spacing)
    }

    /// Extra height added by the spacing.
    pub fn total(&self) -> f32 {
        self.lines.last().map_or(0.0, |l| l.2)
    }

    /// Shift of line `i`.
    pub fn line(&self, i: usize) -> f32 {
        self.lines.get(i).map_or(0.0, |l| l.2)
    }

    /// Shift of the line at layout y `y`.
    pub fn at(&self, y: f32) -> f32 {
        self.lines.iter().find(|l| y < l.1).or(self.lines.last()).map_or(0.0, |l| l.2)
    }

    /// Display y → layout y. A point in the gap after a paragraph belongs to
    /// that paragraph's last line.
    pub fn to_layout(&self, y: f32) -> f32 {
        let mut prev: Option<&(f32, f32, f32)> = None;
        for l in &self.lines {
            if y < l.0 + l.2 {
                return match prev {
                    Some(p) => (y - p.2).min(p.1 - 0.01),
                    None => y - l.2,
                };
            }
            prev = Some(l);
        }
        prev.map_or(y, |p| y - p.2)
    }
}

/// Size a text box should have for its content and auto-resize mode.
pub fn measure(p: &Props) -> (f64, f64) {
    let l = layout(p);
    let h = l.height() as f64 + LineShifts::of(p, &l).total() as f64;
    match p.text_auto_resize {
        TextAutoResize::WidthAndHeight => ((l.width() as f64).ceil(), h.ceil()),
        TextAutoResize::Height => (p.width, h.ceil()),
        TextAutoResize::None => (p.width, p.height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_font_is_bundled_inter() {
        let p = Props { characters: "Hola".into(), ..fg_model::NodeKind::Text.default_props() };
        let l = layout(&p);
        let line = l.lines().next().expect("one line");
        let run = line.runs().next().expect("one run");
        assert_eq!(run.font().data.len(), BUNDLED_FONTS[0].len(), "resolved a system font instead of Inter");
    }

    #[test]
    fn lists_inter_with_all_weights() {
        let inter = list_fonts().iter().find(|f| f.family == "Inter").expect("Inter listed");
        assert_eq!(inter.weights, vec![100, 200, 300, 400, 500, 600, 700, 800, 900]);
        assert!(inter.italic);
        assert!(has_font("inter") && !has_font("No Such Font 123"));
    }

    #[test]
    fn paragraph_spacing_shifts_following_paragraphs() {
        let base = Props { characters: "One two\nThree\n".into(), ..fg_model::NodeKind::Text.default_props() };
        let l = layout(&base);
        assert_eq!(l.lines().count(), 3, "trailing newline gives an empty last line");
        let p = Props { paragraph_spacing: 10.0, ..base.clone() };
        let s = LineShifts::of(&p, &layout(&p));
        assert_eq!((s.line(0), s.line(1), s.line(2), s.total()), (0.0, 10.0, 20.0, 20.0));
        assert_eq!(measure(&p).1, (measure(&base).1 + 20.0));
        // A point in the gap after the first paragraph maps into its line.
        let first = l.lines().next().unwrap().metrics().block_max_coord;
        assert!(s.to_layout(first + 5.0) < first);
        let second_top = l.lines().nth(1).unwrap().metrics().block_min_coord;
        assert_eq!(s.to_layout(second_top + 12.0), second_top + 2.0);
    }

    #[test]
    fn paragraph_indent_moves_first_lines() {
        let base = Props { characters: "A\nB".into(), ..fg_model::NodeKind::Text.default_props() };
        let p = Props { paragraph_indent: 24.0, ..base.clone() };
        let l = layout(&p);
        for line in l.lines() {
            let x = line.runs().next().map(|_| line.metrics().offset).unwrap();
            assert!(x >= 24.0, "line not indented: {x}");
        }
        assert_eq!(measure(&p).0, measure(&base).0 + 24.0);
    }

    #[test]
    fn italic_uses_the_italic_face() {
        let p = Props { characters: "Hola".into(), italic: true, ..fg_model::NodeKind::Text.default_props() };
        let l = layout(&p);
        let run = l.lines().next().unwrap().runs().next().unwrap();
        assert_eq!(run.font().data.len(), BUNDLED_FONTS[1].len());
    }
}
