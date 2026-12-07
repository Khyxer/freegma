//! export_nodes, import_svg and get_css.

use crate::{ApiError, Command, Engine};
use fg_model::{Document, NodeKind};
use serde_json::{Value, json};

fn exec(e: &mut Engine, v: Value) -> Result<Value, ApiError> {
    let cmd: Command = serde_json::from_value(v).unwrap();
    e.execute(cmd, "agent").map(|r| r.json().cloned().unwrap_or_default())
}

fn scene() -> Engine {
    let mut e = Engine::new(Document::new(1));
    exec(
        &mut e,
        json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "name": "Card", "x": 40, "y": 30, "width": 200, "height": 120, "fills": ["#FFFFFF"],
            "children": [
                {"type": "RECTANGLE", "name": "Red", "x": 10, "y": 20, "width": 50, "height": 30, "fills": ["#FF0000"]},
                {"type": "ELLIPSE", "name": "Ring", "x": 100, "y": 40, "width": 60, "height": 60, "fills": [],
                    "strokes": [{"type": "SOLID", "color": "#0000FF"}], "stroke_weight": 4, "stroke_align": "CENTER"},
                {"type": "RECTANGLE", "name": "Grad", "x": 10, "y": 70, "width": 80, "height": 30, "opacity": 0.5,
                    "fills": [{"type": "GRADIENT_LINEAR", "gradient_stops": [{"position": 0, "color": "#00FF00"}, {"position": 1, "color": "#000000"}]}]}
            ]}]}),
    )
    .unwrap();
    e
}

fn svg_of(e: &mut Engine, id: &str) -> String {
    let r = exec(e, json!({"command": "export_nodes", "ids": [id], "format": "SVG"})).unwrap();
    r["exports"][0]["svg"].as_str().unwrap().to_string()
}

#[test]
fn svg_roundtrip_keeps_geometry_and_colors() {
    let mut e = scene();
    let svg = svg_of(&mut e, "1:2");
    assert!(svg.contains("<svg"), "{svg}");
    let r = exec(&mut e, json!({"command": "import_svg", "svg": svg, "x": 400, "y": 50, "name": "Imported"})).unwrap();
    let root: fg_model::NodeId = r["id"].as_str().unwrap().parse().unwrap();
    let doc = e.document();
    let frame = doc.node(root).unwrap();
    assert_eq!((frame.kind, frame.props.name.as_str()), (NodeKind::Frame, "Imported"));
    assert_eq!((frame.props.width, frame.props.height), (200.0, 120.0));
    assert_eq!((frame.props.x, frame.props.y), (400.0, 50.0));

    let vectors: Vec<_> = doc.descendants(root).into_iter().filter_map(|id| doc.get(id)).filter(|n| n.kind == NodeKind::Vector && !n.props.is_mask).collect();
    assert_eq!(vectors.len(), 4, "frame background, rectangle, ring and gradient rectangle");
    // The frame's clip became a mask layer.
    let mask = doc.descendants(root).into_iter().filter_map(|id| doc.get(id)).find(|n| n.props.is_mask).expect("mask layer");
    let mb = doc.page_bounds(mask.id).unwrap();
    assert!((mb.x0 - 400.0).abs() < 0.1 && (mb.y0 - 50.0).abs() < 0.1 && (mb.width() - 200.0).abs() < 0.1, "mask sits on the frame: {mb:?}");
    let bounds = |n: &fg_model::Node| doc.page_bounds(n.id).unwrap();
    // Red rectangle: 50x30 at (10, 20) inside the frame at (400, 50).
    let red = vectors.iter().find(|n| n.props.fills.first().is_some_and(|f| f.primary_color().to_string() == "#FF0000")).expect("red vector");
    let b = bounds(red);
    assert!((b.x0 - 410.0).abs() < 0.1 && (b.y0 - 70.0).abs() < 0.1 && (b.width() - 50.0).abs() < 0.1 && (b.height() - 30.0).abs() < 0.1, "{b:?}");
    // Ring: blue stroke of weight 4.
    let ring = vectors.iter().find(|n| !n.props.strokes.is_empty()).expect("ring");
    assert_eq!(ring.props.strokes[0].primary_color().to_string(), "#0000FF");
    assert!((ring.props.stroke_weight - 4.0).abs() < 0.01);
    // The gradient survives with its stops; the half opacity lives on the wrapping group.
    let grad = vectors.iter().find(|n| matches!(n.props.fills.first(), Some(fg_model::Paint::GradientLinear(_)))).expect("gradient vector");
    let g = grad.props.fills[0].gradient().unwrap();
    assert_eq!(g.gradient_stops.len(), 2);
    assert_eq!(g.gradient_stops[0].color.to_string(), "#00FF00");
    let parent = doc.get(grad.parent.unwrap()).unwrap();
    assert!((parent.props.opacity - 0.5).abs() < 1e-3);
    assert_eq!(parent.kind, NodeKind::Group);
    assert_eq!(parent.props.name, "Grad");

    // One undo step removes the whole import.
    exec(&mut e, json!({"command": "undo"})).unwrap();
    assert!(e.document().get(root).is_none());
}

#[test]
fn imports_external_svg_features() {
    let mut e = Engine::new(Document::new(1));
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80" viewBox="0 0 50 40">
        <g id="Icon" transform="translate(5 5) scale(2)" opacity="0.8">
          <path d="M0 0 H10 V10 H0 Z" fill="#336699" stroke="#000" stroke-width="1" stroke-dasharray="2 1"/>
          <circle cx="20" cy="5" r="4" fill="url(#g)"/>
        </g>
        <defs><radialGradient id="g"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#f00"/></radialGradient></defs>
    </svg>"##;
    let r = exec(&mut e, json!({"command": "import_svg", "svg": svg})).unwrap();
    let root: fg_model::NodeId = r["id"].as_str().unwrap().parse().unwrap();
    let doc = e.document();
    assert_eq!((doc.node(root).unwrap().props.width, doc.node(root).unwrap().props.height), (100.0, 80.0));
    let vectors: Vec<_> = doc.descendants(root).into_iter().filter_map(|id| doc.get(id)).filter(|n| n.kind == NodeKind::Vector).collect();
    assert_eq!(vectors.len(), 2);
    // viewBox scale 2 * group scale 2 (+ translate 5): the square is 40x40 at (10, 10).
    let sq = doc.page_bounds(vectors[0].id).unwrap();
    assert!((sq.x0 - 10.0).abs() < 0.1 && (sq.width() - 40.0).abs() < 0.1, "{sq:?}");
    assert_eq!(vectors[0].props.dash_pattern, vec![8.0, 4.0]);
    assert!(matches!(vectors[1].props.fills.first(), Some(fg_model::Paint::GradientRadial(_))));
    assert!(import_error(&mut e, "<svg><oops").contains("invalid SVG"));
}

fn import_error(e: &mut Engine, svg: &str) -> String {
    exec(e, json!({"command": "import_svg", "svg": svg})).unwrap_err().to_string()
}

#[test]
fn export_settings_persist_and_drive_export_nodes() {
    let mut e = scene();
    exec(
        &mut e,
        json!({"command": "update_nodes", "updates": [{"id": "1:2", "export_settings": [
            {"format": "PNG", "suffix": "@2x", "constraint": {"type": "SCALE", "value": 2}},
            {"format": "SVG"},
            {"format": "JPG", "constraint": {"type": "WIDTH", "value": 100}}]}]}),
    )
    .unwrap();
    // The .fgm keeps them.
    let reopened = Document::from_bytes(&e.document().to_bytes(), 1).unwrap();
    let settings = &reopened.get("1:2".parse().unwrap()).unwrap().props.export_settings;
    assert_eq!(settings.len(), 3);
    assert_eq!(settings[0].suffix, "@2x");
    assert_eq!(settings[2].constraint.value, 100.0);

    let dir = std::env::temp_dir().join(format!("fg-export-test-{}", std::process::id()));
    let r = exec(&mut e, json!({"command": "export_nodes", "ids": ["1:2"], "path": dir.to_string_lossy()})).unwrap();
    let files: Vec<String> = r["exports"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap().rsplit('/').next().unwrap().to_string()).collect();
    assert_eq!(files, ["Card@2x.png", "Card.svg", "Card.jpg"]);
    let png = image::open(dir.join("Card@2x.png")).unwrap();
    assert_eq!((png.width(), png.height()), (400, 240));
    let jpg = image::open(dir.join("Card.jpg")).unwrap();
    assert_eq!(jpg.width(), 100);
    assert!(std::fs::read_to_string(dir.join("Card.svg")).unwrap().starts_with("<svg"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pdf_export() {
    use base64::Engine as _;
    let mut e = scene();
    let r = exec(&mut e, json!({"command": "export_nodes", "ids": ["1:2"], "format": "PDF"})).unwrap();
    let bytes = base64::engine::general_purpose::STANDARD.decode(r["exports"][0]["base64"].as_str().unwrap()).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "not a PDF");
    assert!(bytes.len() > 500);
}

#[test]
fn css_for_auto_layout_and_text() {
    let mut e = Engine::new(Document::new(1));
    exec(
        &mut e,
        json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "name": "Card", "x": 10, "y": 10, "width": 320, "layout_mode": "VERTICAL", "item_spacing": 12,
            "padding_left": 24, "padding_right": 24, "padding_top": 16, "padding_bottom": 16, "corner_radius": 8, "fills": ["#FFFFFF"],
            "strokes": ["#E5E5E5"], "stroke_weight": 1, "layout_sizing_vertical": "HUG",
            "effects": [{"type": "DROP_SHADOW", "color": "#00000040", "offset": {"x": 0, "y": 4}, "radius": 8}],
            "primary_axis_align_items": "SPACE_BETWEEN", "counter_axis_align_items": "CENTER",
            "children": [{"type": "TEXT", "characters": "Title", "font_size": 20, "font_weight": 700, "fills": ["#111111"]},
                         {"type": "TEXT", "characters": "Body", "layout_sizing_horizontal": "FILL"}]}]}),
    )
    .unwrap();
    let css = exec(&mut e, json!({"command": "get_css", "id": "1:2"})).unwrap();
    let css = css.as_str().unwrap();
    for want in [
        "width: 320px;",
        "display: flex;",
        "flex-direction: column;",
        "gap: 12px;",
        "padding: 16px 24px;",
        "justify-content: space-between;",
        "align-items: center;",
        "background: #FFFFFF;",
        "border: 1px solid #E5E5E5;",
        "border-radius: 8px;",
        "box-shadow: 0 4px 8px 0 rgba(0, 0, 0, 0.25);",
    ] {
        assert!(css.contains(want), "missing `{want}` in\n{css}");
    }
    assert!(!css.contains("height:"), "HUG height is omitted:\n{css}");
    let title = exec(&mut e, json!({"command": "get_css", "id": "1:3"})).unwrap();
    let title = title.as_str().unwrap();
    for want in ["color: #111111;", "font-size: 20px;", "font-weight: 700;", "font-family: 'Inter', sans-serif;"] {
        assert!(title.contains(want), "missing `{want}` in\n{title}");
    }
    assert!(!title.contains("position: absolute"), "children in auto layout are in the flow:\n{title}");
    let body = exec(&mut e, json!({"command": "get_css", "id": "1:4"})).unwrap();
    assert!(body.as_str().unwrap().contains("align-self: stretch;"), "{body}");
    let tw = exec(&mut e, json!({"command": "get_css", "id": "1:2", "tailwind": true})).unwrap();
    for want in ["flex", "flex-col", "gap-[12px]", "p-[16px_24px]", "rounded-[8px]", "justify-between"] {
        assert!(tw.as_str().unwrap().split(' ').any(|c| c == want), "missing `{want}` in {tw}");
    }
}
