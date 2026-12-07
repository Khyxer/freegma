//! Text layout (Parley) shared by measuring and drawing, so a text box's
//! auto-size always matches what is rendered.

use fg_model::{Props, TextAlign, TextAutoResize};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontStyle, FontWeight, Layout, LayoutContext, LineHeight, StyleProperty,
};
use serde::Serialize;
use std::cell::RefCell;
use std::sync::OnceLock;

struct TextEngine {
    fonts: FontContext,
    layouts: LayoutContext<()>,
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

/// Lays out a text node's content. Wrapping width depends on
/// `text_auto_resize`: none for WIDTH_AND_HEIGHT, the box width otherwise.
pub fn layout(p: &Props) -> Layout<()> {
    ENGINE.with_borrow_mut(|e| {
        let TextEngine { fonts, layouts } = e;
        let family = format!("\"{}\", sans-serif", p.font_family.replace('"', ""));
        let mut b = layouts.ranged_builder(fonts, &p.characters, 1.0, true);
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
        let mut layout = b.build(&p.characters);
        let max = match p.text_auto_resize {
            TextAutoResize::WidthAndHeight => None,
            TextAutoResize::Height | TextAutoResize::None => Some(p.width.max(1.0) as f32),
        };
        let align = match p.text_align {
            TextAlign::Left => Alignment::Left,
            TextAlign::Center => Alignment::Center,
            TextAlign::Right => Alignment::Right,
        };
        // Alignment is applied while breaking lines, so it must be set first.
        layout.set_alignment(align, AlignmentOptions::default());
        layout.break_all_lines(max);
        layout
    })
}

/// Size a text box should have for its content and auto-resize mode.
pub fn measure(p: &Props) -> (f64, f64) {
    let l = layout(p);
    match p.text_auto_resize {
        TextAutoResize::WidthAndHeight => ((l.width() as f64).ceil(), (l.height() as f64).ceil()),
        TextAutoResize::Height => (p.width, (l.height() as f64).ceil()),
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
    fn italic_uses_the_italic_face() {
        let p = Props { characters: "Hola".into(), italic: true, ..fg_model::NodeKind::Text.default_props() };
        let l = layout(&p);
        let run = l.lines().next().unwrap().runs().next().unwrap();
        assert_eq!(run.font().data.len(), BUNDLED_FONTS[1].len());
    }
}
