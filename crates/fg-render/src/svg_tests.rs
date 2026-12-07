//! SVG export vs the canvas: the SVG rendered with resvg must look like the CPU renderer.

use crate::svg::{export_bounds, export_svg};
use crate::{Camera, cpu::CpuRenderer};
use fg_model::{BlendMode, Color, Document, NodeId, NodeKind, Op, Paint, PropsPatch, StrokeAlign};

fn add(doc: &mut Document, parent: NodeId, kind: NodeKind, patch: PropsPatch) -> NodeId {
    let id = doc.alloc_id();
    let mut props = kind.default_props();
    props.apply(&patch);
    if kind == NodeKind::Text {
        let (w, h) = crate::text::measure(&props);
        props.width = w;
        props.height = h;
    }
    let index = doc.get(parent).unwrap().children.len();
    doc.apply(&Op::Insert { id, kind, parent, index, props: Box::new(props) }).unwrap();
    id
}

fn paint(json: &str) -> Paint {
    serde_json::from_str(json).unwrap()
}

fn solid(hex: &str) -> Paint {
    Paint::solid(hex.parse().unwrap())
}

/// Mean absolute channel difference (0..255) between the CPU render and the
/// SVG export rendered by resvg, both on white.
fn diff(doc: &Document, id: NodeId) -> f64 {
    let b = export_bounds(doc, id).unwrap();
    let svg = export_svg(doc, id).unwrap();
    let (w, h) = (b.width() as u32, b.height() as u32);
    let mut r = CpuRenderer::new(w as u16, h as u16, 0);
    r.render(doc, id, &Camera { zoom: 1.0, pan_x: -b.x0, pan_y: -b.y0 }, Some(Color::WHITE));
    let tree = usvg::Tree::from_str(&svg.svg, &usvg::Options::default()).unwrap_or_else(|e| panic!("{e}\n{}", svg.svg));
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    if std::env::var_os("FG_DUMP_SVG").is_some() {
        std::fs::write("/tmp/claude-1000/s/996281696993/scratchpad/agent-export/out.svg", &svg.svg).unwrap();
        pm.save_png("/tmp/claude-1000/s/996281696993/scratchpad/agent-export/svg.png").unwrap();
        std::fs::write("/tmp/claude-1000/s/996281696993/scratchpad/agent-export/cpu.png", r.to_png().unwrap()).unwrap();
    }
    let (a, b) = (r.pixels(), pm.data());
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.len() as f64
}

fn scene() -> (Document, NodeId) {
    let mut doc = Document::new(1);
    let page = doc.pages()[0];
    let frame = add(&mut doc, page, NodeKind::Frame, PropsPatch { x: Some(20.0), y: Some(20.0), width: Some(200.0), height: Some(160.0), ..Default::default() });
    (doc, frame)
}

#[test]
fn shapes_gradients_and_strokes_match_the_canvas() {
    let (mut doc, frame) = scene();
    let grad = r##"{"type":"GRADIENT_LINEAR","gradient_stops":[{"position":0,"color":"#FF0000"},{"position":1,"color":"#0000FF"}],"gradient_transform":[[0.7,0.7,0],[-0.7,0.7,0.5]]}"##;
    add(&mut doc, frame, NodeKind::Rectangle, PropsPatch { x: Some(10.0), y: Some(10.0), width: Some(80.0), height: Some(60.0), corner_radius: Some(12.0), fills: Some(vec![paint(grad)]), ..Default::default() });
    add(
        &mut doc,
        frame,
        NodeKind::Rectangle,
        PropsPatch {
            x: Some(100.0),
            y: Some(10.0),
            width: Some(80.0),
            height: Some(60.0),
            top_left_radius: Some(Some(20.0)),
            fills: Some(vec![solid("#00AA55")]),
            strokes: Some(vec![Paint::solid(Color::BLACK)]),
            stroke_weight: Some(6.0),
            stroke_align: Some(StrokeAlign::Outside),
            dash_pattern: Some(vec![8.0, 4.0]),
            ..Default::default()
        },
    );
    add(
        &mut doc,
        frame,
        NodeKind::Ellipse,
        PropsPatch {
            x: Some(10.0),
            y: Some(90.0),
            width: Some(70.0),
            height: Some(50.0),
            rotation: Some(20.0),
            opacity: Some(0.6),
            fills: Some(vec![paint(r##"{"type":"GRADIENT_RADIAL","gradient_stops":[{"position":0,"color":"#FFFFFF"},{"position":1,"color":"#9933CC"}]}"##)]),
            strokes: Some(vec![solid("#FF8800")]),
            stroke_weight: Some(4.0),
            stroke_align: Some(StrokeAlign::Inside),
            ..Default::default()
        },
    );
    add(
        &mut doc,
        frame,
        NodeKind::Rectangle,
        PropsPatch {
            x: Some(110.0),
            y: Some(90.0),
            width: Some(60.0),
            height: Some(50.0),
            fills: Some(vec![paint(r##"{"type":"GRADIENT_DIAMOND","gradient_stops":[{"position":0,"color":"#FFFF00"},{"position":1,"color":"#003366"}]}"##)]),
            ..Default::default()
        },
    );
    let d = diff(&doc, frame);
    assert!(d < 3.0, "SVG differs from the canvas: {d}");
}

#[test]
fn text_effects_masks_and_blend() {
    let (mut doc, frame) = scene();
    add(
        &mut doc,
        frame,
        NodeKind::Text,
        PropsPatch { x: Some(10.0), y: Some(10.0), characters: Some("Hello SVG".into()), font_size: Some(28.0), font_weight: Some(700), fills: Some(vec![solid("#222222")]), ..Default::default() },
    );
    let shadowed = serde_json::from_str(r##"[{"type":"DROP_SHADOW","color":"#00000080","offset":{"x":4,"y":6},"radius":6}]"##).unwrap();
    add(&mut doc, frame, NodeKind::Rectangle, PropsPatch { x: Some(20.0), y: Some(60.0), width: Some(60.0), height: Some(50.0), effects: Some(shadowed), fills: Some(vec![solid("#3366FF")]), ..Default::default() });
    let inner = serde_json::from_str(r##"[{"type":"INNER_SHADOW","color":"#000000A0","offset":{"x":3,"y":3},"radius":4}]"##).unwrap();
    add(&mut doc, frame, NodeKind::Rectangle, PropsPatch { x: Some(100.0), y: Some(60.0), width: Some(60.0), height: Some(50.0), effects: Some(inner), fills: Some(vec![solid("#FFCC00")]), ..Default::default() });
    // A mask: the circle clips the rectangle above it.
    add(&mut doc, frame, NodeKind::Ellipse, PropsPatch { x: Some(20.0), y: Some(115.0), width: Some(40.0), height: Some(40.0), is_mask: Some(true), ..Default::default() });
    add(
        &mut doc,
        frame,
        NodeKind::Rectangle,
        PropsPatch { x: Some(10.0), y: Some(120.0), width: Some(80.0), height: Some(30.0), fills: Some(vec![solid("#CC0000")]), blend_mode: Some(BlendMode::Multiply), ..Default::default() },
    );
    let d = diff(&doc, frame);
    assert!(d < 4.0, "SVG differs from the canvas: {d}");
}

#[test]
fn export_is_standalone_and_skips_hidden() {
    let (mut doc, frame) = scene();
    add(&mut doc, frame, NodeKind::Rectangle, PropsPatch { visible: Some(false), name: Some("Ghost".into()), ..Default::default() });
    add(&mut doc, frame, NodeKind::Text, PropsPatch { characters: Some("Hi".into()), ..Default::default() });
    let svg = export_svg(&doc, frame).unwrap();
    assert!(svg.svg.starts_with("<svg ") && svg.svg.ends_with("</svg>"));
    assert!(!svg.svg.contains("Ghost") && !svg.svg.contains("<text"), "text must be outlines");
    assert_eq!((svg.width, svg.height), (200.0, 160.0));
}
