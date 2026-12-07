//! Freegma command API: the single way to read and change a document.
//!
//! The desktop UI, the live socket used by agents and the headless MCP server
//! all go through [`Engine::execute`], so agents can do everything a user can.

mod assets;
pub mod css;
mod io;
mod svg_import;
pub use assets::variable_value;
pub mod commands;
mod engine;
#[cfg(unix)]
pub mod live;
pub mod tree;
pub mod variants;

pub use commands::Command;
pub use svg_import::svg_size;
pub use engine::{Activity, Engine, save_document, instance_property_values, page_background};

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(transparent)]
    Document(#[from] fg_model::DocumentError),
    #[error("{0}")]
    Invalid(String),
    #[error("unknown ref '${0}': refs must be defined earlier in the same request")]
    UnknownRef(String),
    #[error("render failed: {0}")]
    Render(String),
}

/// Result of a command.
#[derive(Debug, Clone)]
pub enum Response {
    Json(serde_json::Value),
    Image { png: Vec<u8>, width: u32, height: u32 },
}

impl Response {
    pub fn json(&self) -> Option<&serde_json::Value> {
        match self {
            Response::Json(v) => Some(v),
            Response::Image { .. } => None,
        }
    }
}

/// Orientation for agents, served as MCP server instructions.
pub const AGENT_GUIDE: &str = r##"Freegma is a vector design tool (like Figma). You edit a document made of pages and layers.

Model
- Tree: PAGE > layers. FRAME and GROUP can contain children; RECTANGLE, ELLIPSE, TEXT and VECTOR can't.
- VECTOR: free-form shapes from SVG path data, e.g. {"type":"VECTOR","vector_paths":[{"data":"M 0 0 L 24 12 L 0 24 Z"}],"fills":["#000000"],"strokes":[]} (default: 1px black stroke, no fill). Path coordinates are added to x/y; Freegma then moves x/y to the paths' top-left. Resizing scales the paths. Strokes: stroke_cap, stroke_join, dash_pattern.
- Ids look like "1:23". Children order is bottom to top (last child is drawn on top).
- x/y are relative to the parent, in pixels; y grows downward. rotation is in degrees, clockwise.
- Colors are hex strings: "#RRGGBB" or "#RRGGBBAA". fills/strokes are arrays of paints; a bare color string is a solid paint, e.g. "fills": ["#0D99FF"].
- Gradients: {"type":"GRADIENT_LINEAR","gradient_stops":[{"position":0,"color":"#FF3366"},{"position":1,"color":"#3366FF"}]} goes left to right; also GRADIENT_RADIAL, GRADIENT_ANGULAR, GRADIENT_DIAMOND. "gradient_transform" changes the direction, e.g. top to bottom: [[0,1,0],[-1,0,1]].
- Images: create_image places a PNG/JPEG/WebP/GIF (absolute "path" or base64 "data") as a rectangle with an IMAGE fill. For an image fill on an existing layer, add_image returns an image_hash: {"type":"IMAGE","image_hash":"…","scale_mode":"FILL"} (FILL, FIT, CROP, TILE).
- Shapes: boolean_operation combines sibling shapes (UNION, SUBTRACT, INTERSECT, EXCLUDE) into one painted shape; flatten_nodes turns it (or any shape/group) into a VECTOR. "is_mask": true on a layer clips the layers above it in the same group/frame to its shape (the mask itself isn't drawn).
- "effects": DROP_SHADOW / INNER_SHADOW ({"color":"#00000040","offset":{"x":0,"y":4},"radius":8,"spread":0}), LAYER_BLUR ({"radius":4}). "blend_mode" uses Figma's names (MULTIPLY, SCREEN, OVERLAY…).
- Text: font_family, font_size, font_weight, italic, line_height, letter_spacing, paragraph_spacing, paragraph_indent, text_decoration (UNDERLINE, STRIKETHROUGH), text_case (UPPER, LOWER, TITLE), text_align, text_auto_resize. list_fonts shows the installed families and their weights.
- Mixed styles in one text: set_text_style with start/end (character indices), e.g. bold the first word: {"ids":["1:5"],"start":0,"end":5,"style":{"font_weight":700}}.
- Frames clip their content and have a white fill by default; rectangles and ellipses default to #D9D9D9; text defaults to black Inter 16px and auto-sizes to its content.

Auto layout (prefer it for UI: no coordinates to compute, content reflows)
- A FRAME with "layout_mode": "VERTICAL" or "HORIZONTAL" stacks its children; set "item_spacing" and "padding_left/right/top/bottom".
- "primary_axis_align_items" (MIN, CENTER, MAX, SPACE_BETWEEN) distributes along the direction; "counter_axis_align_items" (MIN, CENTER, MAX) aligns across it.
- Sizing per layer: "layout_sizing_horizontal"/"layout_sizing_vertical" = FIXED (use width/height), HUG (fit content: auto layout frames, text) or FILL (stretch inside an auto layout parent).
- x/y of children in auto layout are computed for you; "layout_positioning": "ABSOLUTE" opts a child out.
- "layout_wrap": "WRAP" (HORIZONTAL, fixed width) flows children into rows; "counter_axis_spacing" is the row gap. min_width/max_width/min_height/max_height limit HUG and FILL sizes.
- Outside auto layout, "constraints": {"horizontal": MIN|MAX|CENTER|STRETCH|SCALE, "vertical": ...} say how a layer follows its frame when the frame (or an instance) is resized. "layout_grids" adds column/row/grid guides to a frame.
- Example card: {"type":"FRAME","layout_mode":"VERTICAL","item_spacing":12,"padding_left":24,"padding_right":24,"padding_top":24,"padding_bottom":24,"width":320,"layout_sizing_vertical":"HUG","children":[{"type":"TEXT","characters":"Title","font_size":20,"font_weight":700},{"type":"TEXT","characters":"Body","layout_sizing_horizontal":"FILL"}]}

Styles and variables (design tokens; prefer them for colors, type and spacing a design repeats)
- list_styles / list_variables show what exists. Styles: set_styles creates PAINT, TEXT and EFFECT styles; apply them with update_nodes "fill_style_id", "stroke_style_id", "effect_style_id", "text_style_id".
- Variables live in collections with modes: set_variable_collection {"name":"Theme","modes":["Light","Dark"]}, then set_variables {"collection":"Theme","variables":[{"name":"color/bg","type":"COLOR","values":{"Light":"#FFFFFF","Dark":"#111111"}}]}. Values can alias other variables: {"alias":"color/blue"}.
- bind_variable links a property to a variable: {"ids":["1:5"],"field":"fills.0","variable":"color/bg"}; numbers work for item_spacing, padding_*, corner_radius, width, font_size…
- A frame (or page) chooses the mode for itself and its children: update_nodes "explicit_variable_modes": {"Theme":"Dark"}.
- Styled and bound properties update automatically when the style or variable changes; setting such a property directly detaches it.

Components (reuse instead of copying)
- create_component turns a frame into a main COMPONENT; create_instance places INSTANCEs of it (or create_nodes with {"type":"INSTANCE","component_id":"1:2"}).
- Editing the component updates every instance. Changing a property on a layer inside an instance makes it an override (listed in "overridden"); reset_overrides undoes that.
- Instances can't gain or lose layers: change the main component, hide a layer with "visible": false, or detach_instance.
- Swap an instance to another component by updating its "component_id".
- Variants: name components like "size=lg, state=hover" and combine_as_variants them into a COMPONENT_SET. create_instance accepts the set plus "variant": {"size": "lg"}; set_variant switches existing instances (overrides are kept). get_tree shows variant={...} on instances and options={...} on sets.
- Component properties: add_component_property exposes a layer of a component (TEXT, BOOLEAN visibility, INSTANCE_SWAP for nested instances). Then set_component_properties (or create_instance "properties") on instances instead of editing their inner layers. Instances show props={...} in get_tree.

Working efficiently
- Start with get_document, then get_tree (compact text outline; only non-default properties are listed).
- Build whole structures in one create_nodes call using nested "children". Give nodes a "ref" and refer to them as "$ref" later in the same request.
- Use batch to combine several commands into one atomic, undoable step.
- duplicate_nodes copies layers (e.g. repeat a card), group_nodes/ungroup_nodes organize them. GROUPs always resize to fit their children.
- Outside auto layout, align_nodes / distribute_nodes line layers up and space them; reorder_nodes changes stacking.
- Handoff: export_nodes writes PNG/JPG/SVG/PDF (to an absolute "path", or returns SVG text/base64); "export_settings" on a layer lists its exports. import_svg brings SVG in as editable layers; get_css gives CSS (or Tailwind) for a layer.
- After changing something visual, call render on the frame you edited to check the result.
- Errors are descriptive and nothing is applied when a request fails; fix the request and retry.
"##;

#[cfg(test)]
mod io_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixel accessor for a PNG: (x, y) -> RGBA.
    fn image_rgba(png: &[u8]) -> impl Fn(u32, u32) -> [u8; 4] + use<> {
        let img = image::load_from_memory(png).unwrap().into_rgba8();
        move |x, y| img.get_pixel(x, y).0
    }
    use fg_model::Document;
    use serde_json::json;

    fn exec(e: &mut Engine, v: serde_json::Value) -> Result<serde_json::Value, ApiError> {
        let cmd: Command = serde_json::from_value(v).unwrap();
        e.execute(cmd, "agent").map(|r| r.json().cloned().unwrap_or_default())
    }

    #[test]
    fn create_tree_with_refs_and_undo() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "batch", "label": "Card", "commands": [
            {"command": "create_nodes", "nodes": [{"type": "FRAME", "ref": "card", "name": "Card", "width": 320, "height": 200,
                "children": [{"type": "TEXT", "ref": "title", "characters": "Hello", "font_size": 20}]}]},
            {"command": "update_nodes", "updates": [{"id": "$title", "x": 16, "y": 16}]},
        ]}))
        .unwrap();
        assert_eq!(r["results"][1]["updated"], 1);
        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        let tree = tree.as_str().unwrap();
        assert!(tree.contains("FRAME 1:2 \"Card\" 0,0 320x200"), "{tree}");
        assert!(tree.contains("TEXT 1:3 \"Hello\" 16,16"), "{tree}");

        // A different author's undo doesn't touch the agent's change.
        let r = e.execute(Command::Undo(Default::default()), "user").unwrap();
        assert_eq!(r.json().unwrap()["done"], false);
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(e.document().len(), 2);
        exec(&mut e, json!({"command": "redo"})).unwrap();
        assert_eq!(e.document().len(), 4);
    }

    #[test]
    fn images_create_validate_undo_save() {
        use base64::Engine as _;
        let mut e = Engine::new(Document::new(1));
        let data = base64::engine::general_purpose::STANDARD.encode(fg_model::sample_png());
        let r = exec(&mut e, json!({"command": "create_image", "data": format!("data:image/png;base64,{data}"), "width": 100})).unwrap();
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(100.0), Some(50.0)), "keeps proportions");
        let hash = r["image_hash"].as_str().unwrap().to_string();
        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        assert!(tree.as_str().unwrap().contains(&format!("fills=[IMAGE({hash} FILL)]")), "{tree}");

        let err = exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "fills": [{"type": "IMAGE", "image_hash": "deadbeef"}]}]})).unwrap_err();
        assert!(err.to_string().contains("unknown image_hash"), "{err}");
        let err = exec(&mut e, json!({"command": "add_image", "path": "/x.png", "data": "AAAA"})).unwrap_err();
        assert!(err.to_string().contains("exactly one"), "{err}");

        // Undo removes the layer; the image stays available for redo.
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert!(e.document().get("1:2".parse().unwrap()).is_none());
        exec(&mut e, json!({"command": "redo"})).unwrap();
        let back = Document::from_bytes(&e.document().to_bytes(), 1).unwrap();
        assert!(back.image(&hash).is_some());
        assert_eq!(back.to_json(), e.document().to_json());
    }

    #[test]
    fn move_nodes_index_keep_position_and_last_page() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "name": "a"}, {"type": "RECTANGLE", "name": "b"},
            {"type": "RECTANGLE", "name": "c"}, {"type": "RECTANGLE", "name": "d"},
            {"type": "FRAME", "name": "F", "x": 100, "y": 50, "width": 200, "height": 200, "rotation": 30},
        ]}))
        .unwrap();
        let names = |e: &Engine| -> Vec<String> {
            let doc = e.document();
            doc.get(e.current_page()).unwrap().children.iter().map(|c| doc.get(*c).unwrap().props.name.clone()).collect()
        };
        // Index among the other children: a, c, F stay; b and d go between a and c.
        exec(&mut e, json!({"command": "move_nodes", "ids": ["1:5", "1:3"], "parent": "1:1", "index": 1})).unwrap();
        assert_eq!(names(&e), ["a", "d", "b", "c", "F"]);

        // Into a rotated frame, staying put on the page.
        let id: fg_model::NodeId = "1:2".parse().unwrap();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "x": 150, "y": 80, "width": 40, "height": 20, "rotation": 10}]})).unwrap();
        let before = e.document().page_transform(id);
        exec(&mut e, json!({"command": "move_nodes", "ids": ["1:2"], "parent": "1:6", "keep_position": true})).unwrap();
        let after = e.document().page_transform(id);
        for (a, b) in before.as_coeffs().iter().zip(after.as_coeffs()) {
            assert!((a - b).abs() < 1e-2, "{before:?} vs {after:?}");
        }
        assert!((e.document().get(id).unwrap().props.rotation - -20.0).abs() < 1e-6);

        // The last page can't go.
        let err = exec(&mut e, json!({"command": "delete_nodes", "ids": ["1:1"]})).unwrap_err();
        assert!(err.to_string().contains("at least one page"), "{err}");
        assert_eq!(e.document().pages().len(), 1);
    }

    #[test]
    fn reorder_align_distribute() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "name": "a", "x": 0, "y": 0, "width": 10, "height": 10},
            {"type": "RECTANGLE", "name": "b", "x": 30, "y": 5, "width": 20, "height": 10},
            {"type": "RECTANGLE", "name": "c", "x": 100, "y": 20, "width": 10, "height": 30},
            {"type": "RECTANGLE", "name": "d", "x": 0, "y": 0, "width": 5, "height": 5},
        ]}))
        .unwrap();
        let names = |e: &Engine| -> Vec<String> {
            let doc = e.document();
            doc.get(e.current_page()).unwrap().children.iter().map(|c| doc.get(*c).unwrap().props.name.clone()).collect()
        };
        let xy = |e: &Engine, id: &str| {
            let p = &e.document().get(id.parse().unwrap()).unwrap().props;
            (p.x, p.y)
        };
        exec(&mut e, json!({"command": "reorder_nodes", "ids": ["1:2", "1:3"], "order": "BRING_FORWARD"})).unwrap();
        assert_eq!(names(&e), ["c", "a", "b", "d"]);
        exec(&mut e, json!({"command": "reorder_nodes", "ids": ["1:5"], "order": "SEND_TO_BACK"})).unwrap();
        assert_eq!(names(&e), ["d", "c", "a", "b"]);
        exec(&mut e, json!({"command": "reorder_nodes", "ids": ["1:5", "1:2"], "order": "BRING_TO_FRONT"})).unwrap();
        assert_eq!(names(&e), ["c", "b", "d", "a"]);

        exec(&mut e, json!({"command": "align_nodes", "ids": ["1:2", "1:3", "1:4"], "align": "BOTTOM"})).unwrap();
        assert_eq!((xy(&e, "1:2").1, xy(&e, "1:3").1, xy(&e, "1:4").1), (40.0, 40.0, 20.0));
        exec(&mut e, json!({"command": "distribute_nodes", "ids": ["1:2", "1:3", "1:4"], "axis": "HORIZONTAL"})).unwrap();
        // Span 0..110, sizes 40: gaps of 35.
        assert_eq!((xy(&e, "1:2").0, xy(&e, "1:3").0, xy(&e, "1:4").0), (0.0, 45.0, 100.0));
        let r = exec(&mut e, json!({"command": "distribute_nodes", "ids": ["1:2", "1:3"], "axis": "HORIZONTAL", "spacing": 8})).unwrap();
        assert_eq!((xy(&e, "1:3").0, r["spacing"].as_f64()), (18.0, Some(8.0)));
        assert!(exec(&mut e, json!({"command": "align_nodes", "ids": ["1:2"], "align": "LEFT"})).is_err(), "alone on the page");

        // Inside a rotated frame a single layer aligns to the frame (in page space).
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "x": 200, "y": 0, "width": 100, "height": 100,
            "children": [{"type": "RECTANGLE", "ref": "r", "x": 10, "y": 10, "width": 20, "height": 20}]}]})).unwrap();
        exec(&mut e, json!({"command": "align_nodes", "ids": ["1:7"], "align": "RIGHT"})).unwrap();
        assert_eq!(xy(&e, "1:7"), (80.0, 10.0));
    }

    #[test]
    fn per_corner_radii_and_null_resets() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "width": 100, "height": 100, "fills": ["#FF0000"], "corner_radius": 40, "top_left_radius": 0}
        ]}))
        .unwrap();
        let id: fg_model::NodeId = "1:2".parse().unwrap();
        let props = |e: &Engine| e.document().get(id).unwrap().props.clone();
        assert_eq!(props(&e).corner_radii(), [0.0, 40.0, 40.0, 40.0]);
        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        assert!(tree.as_str().unwrap().contains("top_left_radius=0"), "{tree}");

        // Pixels: the top-left corner is square, the bottom-right one is rounded.
        let page = e.current_page();
        let img = image_rgba(&fg_render::cpu::export_png(e.document(), page, 1.0, 1000, None).unwrap().png);
        assert_eq!(img(1, 1)[0], 255, "square corner");
        assert_eq!(img(98, 98)[3], 0, "rounded corner");

        // Saved and loaded with the document.
        let back = Document::from_bytes(&e.document().to_bytes(), 1).unwrap();
        assert_eq!(back.get(id).unwrap().props.corner_radii(), [0.0, 40.0, 40.0, 40.0]);

        // null goes back to the uniform radius; a uniform radius resets every corner.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "top_left_radius": null, "bottom_left_radius": 5}]})).unwrap();
        assert_eq!(props(&e).corner_radii(), [40.0, 40.0, 40.0, 5.0]);
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "corner_radius": 8}]})).unwrap();
        assert_eq!(props(&e).corner_radii(), [8.0; 4]);
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(props(&e).corner_radii(), [40.0, 40.0, 40.0, 5.0], "one undo step");
    }

    #[test]
    fn vectors_keep_paths_and_box_in_sync() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "VECTOR", "x": 5, "vector_paths": [{"data": "M 10 20 L 110 20 L 60 70 Z"}]}
        ]}))
        .unwrap();
        let v = |e: &Engine| e.document().get("1:2".parse().unwrap()).unwrap().props.clone();
        let p = v(&e);
        assert_eq!((p.x, p.y, p.width, p.height), (15.0, 20.0, 100.0, 50.0), "box moves to the paths' bounds");
        assert_eq!(p.vector_paths[0].data, "M 0 0 L 100 0 L 50 50 Z");

        // Resizing scales the paths.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "width": 200, "height": 25}]})).unwrap();
        assert_eq!(v(&e).vector_paths[0].data, "M 0 0 L 200 0 L 100 25 Z");
        // Unrelated edits don't touch them (no drift from rounding).
        let before = v(&e).vector_paths.clone();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "name": "Tri"}]})).unwrap();
        assert_eq!(v(&e).vector_paths, before);

        // New paths on a rotated vector: the shape stays where the paths say on screen.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "rotation": 90}]})).unwrap();
        let t_before = e.document().page_transform("1:2".parse().unwrap());
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "vector_paths": [{"data": "M 50 10 L 250 10 L 150 35 Z"}]}]})).unwrap();
        let t_after = e.document().page_transform("1:2".parse().unwrap());
        let p = v(&e);
        assert_eq!((p.width, p.height), (200.0, 25.0));
        let (a, b) = (t_before * kurbo::Point::new(50.0, 10.0), t_after * kurbo::Point::new(0.0, 0.0));
        assert!((a - b).hypot() < 1e-6, "{a:?} vs {b:?}");

        let err = exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "vector_paths": [{"data": "M 0 0 Q"}]}]})).unwrap_err();
        assert!(err.to_string().contains("invalid SVG path data"), "{err}");
    }

    #[test]
    fn booleans_flatten_and_masks() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "x": 0, "y": 0, "width": 100, "height": 100, "fills": ["#FF0000"]},
            {"type": "ELLIPSE", "x": 25, "y": 25, "width": 50, "height": 50},
        ]}))
        .unwrap();
        let r = exec(&mut e, json!({"command": "boolean_operation", "ids": ["1:2", "1:3"], "operation": "SUBTRACT"})).unwrap();
        let b: fg_model::NodeId = r["id"].as_str().unwrap().parse().unwrap();
        let n = e.document().get(b).unwrap().clone();
        assert_eq!(n.kind, fg_model::NodeKind::BooleanOperation);
        assert_eq!(n.props.name, "Subtract");
        assert_eq!(n.props.fills, e.document().get("1:2".parse().unwrap()).unwrap().props.fills, "takes the bottom layer's paints");
        assert!(exec(&mut e, json!({"command": "boolean_operation", "ids": ["1:2"]})).is_err());
        // Frames can't go inside a boolean.
        let err = exec(&mut e, json!({"command": "create_nodes", "parent": b.to_string(), "nodes": [{"type": "FRAME"}]})).unwrap_err();
        assert!(err.to_string().contains("can't be placed inside"), "{err}");

        // Pixels: red ring with a transparent hole.
        let page = e.current_page();
        let render = |e: &Engine| fg_render::cpu::export_png(e.document(), page, 1.0, 1000, None).unwrap();
        let img = image_rgba(&render(&e).png);
        assert_eq!(img(5, 50)[0], 255, "ring");
        assert_eq!(img(50, 50)[3], 0, "hole");

        // Flatten keeps the id, the outline and the paints.
        exec(&mut e, json!({"command": "flatten_nodes", "ids": [b.to_string()]})).unwrap();
        let n = e.document().get(b).unwrap().clone();
        assert_eq!(n.kind, fg_model::NodeKind::Vector);
        assert!(n.children.is_empty());
        assert_eq!((n.props.width, n.props.height), (100.0, 100.0));
        assert_eq!(n.props.vector_paths[0].winding_rule, fg_model::WindingRule::Evenodd);
        let img = image_rgba(&render(&e).png);
        assert_eq!((img(5, 50)[0], img(50, 50)[3]), (255, 0), "same look after flattening");
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(e.document().get(b).unwrap().kind, fg_model::NodeKind::BooleanOperation, "undo restores the boolean");
        assert_eq!(e.document().get(b).unwrap().children.len(), 2);
        exec(&mut e, json!({"command": "ungroup_nodes", "ids": [b.to_string()]})).unwrap();
        assert!(e.document().get(b).is_none());

        // A mask clips what's above it in its group.
        exec(&mut e, json!({"command": "batch", "commands": [
            {"command": "group_nodes", "ids": ["1:2", "1:3"]},
            {"command": "update_nodes", "updates": [{"id": "1:3", "is_mask": false}, {"id": "1:2", "is_mask": true}]},
        ]}))
        .unwrap();
        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        assert!(tree.as_str().unwrap().contains("is_mask=true"), "{tree}");
    }

    #[test]
    fn failed_request_changes_nothing() {
        let mut e = Engine::new(Document::new(1));
        let before = e.document().to_json();
        let err = exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "FRAME"}, {"type": "RECTANGLE", "children": [{"type": "TEXT"}]}
        ]}))
        .unwrap_err();
        assert!(err.to_string().contains("can't have children"));
        assert_eq!(e.document().to_json(), before);
        let err = exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "$nope", "x": 1}]})).unwrap_err();
        assert!(err.to_string().contains("unknown ref"));
    }

    #[test]
    fn group_duplicate_ungroup() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "x": 100, "y": 50, "width": 20, "height": 20},
            {"type": "ELLIPSE", "x": 140, "y": 90, "width": 10, "height": 10}
        ]})).unwrap();
        let g = exec(&mut e, json!({"command": "group_nodes", "ids": ["1:2", "1:3"]})).unwrap();
        let gid = g["id"].as_str().unwrap().to_string();
        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        let tree = tree.as_str().unwrap();
        assert!(tree.contains(&format!("GROUP {gid} \"Group\" 100,50 50x50")), "{tree}");
        assert!(tree.contains("RECTANGLE 1:2 \"Rectangle\" 0,0") && tree.contains("ELLIPSE 1:3 \"Ellipse\" 40,40"), "{tree}");

        // Moving a child refits the group without moving anything on screen.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:3", "x": 60}]})).unwrap();
        let b = e.document().page_bounds("1:3".parse().unwrap()).unwrap();
        assert_eq!((b.x0, b.y0), (160.0, 90.0));
        let gb = e.document().page_bounds(gid.parse().unwrap()).unwrap();
        assert_eq!((gb.x0, gb.width()), (100.0, 70.0));

        let d = exec(&mut e, json!({"command": "duplicate_nodes", "ids": [gid], "offset_x": 200})).unwrap();
        let copy = d["duplicated"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(e.document().page_bounds(copy.parse().unwrap()).unwrap().x0, 300.0);
        assert_eq!(e.document().node(copy.parse().unwrap()).unwrap().children.len(), 2);

        exec(&mut e, json!({"command": "ungroup_nodes", "ids": [gid]})).unwrap();
        assert!(e.document().get(gid.parse().unwrap()).is_none());
        assert_eq!(e.document().page_bounds("1:3".parse().unwrap()).unwrap().x0, 160.0);

        // Deleting every child of a group removes the group.
        let kids: Vec<String> = e.document().node(copy.parse().unwrap()).unwrap().children.iter().map(|c| c.to_string()).collect();
        exec(&mut e, json!({"command": "delete_nodes", "ids": kids})).unwrap();
        assert!(e.document().get(copy.parse().unwrap()).is_none());
    }

    #[test]
    fn node_spec_roundtrips_through_create() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "name": "Card", "x": 10, "width": 200, "height": 120,
            "corner_radius": 8, "children": [{"type": "TEXT", "characters": "Hola", "font_weight": 700}]}]})).unwrap();
        let spec = tree::node_spec(e.document(), "1:2".parse().unwrap()).unwrap();
        exec(&mut e, json!({"command": "create_nodes", "nodes": [spec]})).unwrap();
        let a = tree::tree_json(e.document(), "1:2".parse().unwrap(), None);
        let b = tree::tree_json(e.document(), "1:4".parse().unwrap(), None);
        let strip = |mut v: serde_json::Value| {
            v.as_object_mut().unwrap().remove("id");
            v["children"][0].as_object_mut().unwrap().remove("id");
            v
        };
        assert_eq!(strip(a), strip(b));
    }

    fn bounds(e: &Engine, id: &str) -> (f64, f64, f64, f64) {
        let n = e.document().node(id.parse().unwrap()).unwrap();
        (n.props.x, n.props.y, n.props.width, n.props.height)
    }

    #[test]
    fn auto_layout_vertical_hug_and_fill() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "ref": "card", "width": 300,
            "layout_mode": "VERTICAL", "item_spacing": 10, "padding_left": 20, "padding_right": 20, "padding_top": 16, "padding_bottom": 16,
            "layout_sizing_vertical": "HUG",
            "children": [
                {"type": "RECTANGLE", "width": 50, "height": 40},
                {"type": "RECTANGLE", "height": 30, "layout_sizing_horizontal": "FILL"},
                {"type": "TEXT", "characters": "Un texto largo que debería partirse en varias líneas", "layout_sizing_horizontal": "FILL"}
            ]}]})).unwrap();
        // Card 1:2; children 1:3, 1:4, 1:5.
        assert_eq!(bounds(&e, "1:3"), (20.0, 16.0, 50.0, 40.0));
        assert_eq!(bounds(&e, "1:4"), (20.0, 66.0, 260.0, 30.0));
        let (tx, ty, tw, th) = bounds(&e, "1:5");
        assert_eq!((tx, ty, tw), (20.0, 106.0, 260.0));
        assert!(th > 30.0, "text wrapped to several lines: {th}");
        let (_, _, cw, ch) = bounds(&e, "1:2");
        assert_eq!(cw, 300.0);
        assert_eq!(ch, 16.0 + 40.0 + 10.0 + 30.0 + 10.0 + th + 16.0);

        // Changing a child re-flows and re-hugs; undo restores everything.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:3", "height": 100}]})).unwrap();
        assert_eq!(bounds(&e, "1:4").1, 126.0);
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(bounds(&e, "1:4").1, 66.0);
    }

    #[test]
    fn auto_layout_horizontal_alignment() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "width": 300, "height": 100,
            "layout_mode": "HORIZONTAL", "primary_axis_align_items": "SPACE_BETWEEN", "counter_axis_align_items": "CENTER",
            "children": [
                {"type": "RECTANGLE", "width": 50, "height": 20},
                {"type": "RECTANGLE", "width": 50, "height": 40},
                {"type": "ELLIPSE", "width": 50, "height": 60, "layout_positioning": "ABSOLUTE", "x": 7, "y": 7}
            ]}]})).unwrap();
        assert_eq!(bounds(&e, "1:3"), (0.0, 40.0, 50.0, 20.0));
        assert_eq!(bounds(&e, "1:4"), (250.0, 30.0, 50.0, 40.0));
        assert_eq!(bounds(&e, "1:5"), (7.0, 7.0, 50.0, 60.0), "absolute children keep their position");
    }

    #[test]
    fn components_sync_to_instances_with_overrides() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "name": "Button", "width": 120, "height": 40, "fills": ["#0D99FF"],
            "children": [{"type": "TEXT", "ref": "label", "characters": "OK", "fills": ["#FFFFFF"]}]}]})).unwrap();
        let c = exec(&mut e, json!({"command": "create_component", "ids": ["1:2"]})).unwrap();
        assert_eq!(c["id"], "1:2");
        assert_eq!(e.document().node("1:2".parse().unwrap()).unwrap().kind, fg_model::NodeKind::Component);
        let a = exec(&mut e, json!({"command": "create_instance", "component": "1:2", "x": 200})).unwrap();
        let b = exec(&mut e, json!({"command": "create_instance", "component": "1:2", "x": 400})).unwrap();
        let (a, b) = (a["id"].as_str().unwrap().to_string(), b["id"].as_str().unwrap().to_string());
        let child = |e: &Engine, inst: &str| e.document().node(inst.parse().unwrap()).unwrap().children[0];

        // Override the label text in instance A.
        let a_label = child(&e, &a).to_string();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": a_label, "characters": "Cancelar"}]})).unwrap();

        // Main component changes: color and label color propagate; A keeps its text.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "fills": ["#14AE5C"]}, {"id": "1:3", "characters": "Aceptar", "fills": ["#000000"]}]})).unwrap();
        let doc = e.document();
        let fill = |id: &str| doc.node(id.parse().unwrap()).unwrap().props.fills[0].clone();
        assert_eq!(fill(&a), fill("1:2"));
        assert_eq!(fill(&b), fill("1:2"));
        let al = doc.node(child(&e, &a)).unwrap();
        let bl = doc.node(child(&e, &b)).unwrap();
        assert_eq!(al.props.characters, "Cancelar");
        assert!(al.props.width > bl.props.width, "overridden text keeps measuring itself: {} vs {}", al.props.width, bl.props.width);
        assert_eq!(bl.props.characters, "Aceptar");
        assert_eq!(al.props.fills, bl.props.fills, "non-overridden props still sync");
        assert_eq!(doc.node(a.parse().unwrap()).unwrap().props.x, 200.0, "instances keep their position");

        // Adding a layer to the component adds it to every instance.
        exec(&mut e, json!({"command": "create_nodes", "parent": "1:2", "nodes": [{"type": "ELLIPSE", "width": 8, "height": 8}]})).unwrap();
        assert_eq!(e.document().node(b.parse().unwrap()).unwrap().children.len(), 2);

        // Structure inside instances is protected.
        let err = exec(&mut e, json!({"command": "delete_nodes", "ids": [a_label]})).unwrap_err().to_string();
        assert!(err.contains("main component"), "{err}");

        // Reset overrides brings A back in line; detach makes B independent.
        exec(&mut e, json!({"command": "reset_overrides", "ids": [a.clone()]})).unwrap();
        assert_eq!(e.document().node(child(&e, &a)).unwrap().props.characters, "Aceptar");
        exec(&mut e, json!({"command": "detach_instance", "ids": [b.clone()]})).unwrap();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:3", "characters": "Listo"}]})).unwrap();
        assert_eq!(e.document().node(child(&e, &a)).unwrap().props.characters, "Listo");
        assert_eq!(e.document().node(child(&e, &b)).unwrap().props.characters, "Aceptar");

        // Undo the whole thing step by step works.
        for _ in 0..8 {
            exec(&mut e, json!({"command": "undo"})).unwrap();
        }
        assert_eq!(e.document().node("1:2".parse().unwrap()).unwrap().kind, fg_model::NodeKind::Component);
    }

    #[test]
    fn nested_components_propagate() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "COMPONENT", "name": "Icon", "width": 16, "height": 16, "fills": ["#FF0000"]}]})).unwrap();
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "COMPONENT", "ref": "card", "name": "Card", "width": 100, "height": 100,
            "children": [{"type": "INSTANCE", "component_id": "1:2"}]}]})).unwrap();
        let card = e.document().find_by_name("Card").unwrap();
        let card_inst = exec(&mut e, json!({"command": "create_instance", "component": card.to_string()})).unwrap()["id"].as_str().unwrap().to_string();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:2", "fills": ["#00FF00"]}]})).unwrap();
        let doc = e.document();
        let inner = doc.node(card_inst.parse().unwrap()).unwrap().children[0];
        assert_eq!(doc.node(inner).unwrap().props.fills, doc.node("1:2".parse().unwrap()).unwrap().props.fills);
    }

    #[test]
    fn variants_switch_and_keep_overrides() {
        let mut e = Engine::new(Document::new(1));
        let button = |name: &str, color: &str, x: i32| json!({"type": "COMPONENT", "name": name, "x": x, "width": 100, "height": 40, "fills": [color],
            "children": [{"type": "TEXT", "name": "Label", "characters": "OK"}]});
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            button("state=default, size=md", "#0D99FF", 0),
            button("state=hover, size=md", "#0B7FD4", 120),
            button("state=default, size=lg", "#0D99FF", 240),
        ]})).unwrap();
        let set = exec(&mut e, json!({"command": "combine_as_variants", "ids": ["1:2", "1:4", "1:6"], "name": "Button"})).unwrap();
        assert_eq!(set["options"]["state"], json!(["default", "hover"]));
        let set_id = set["id"].as_str().unwrap().to_string();

        // Instance of the set → first variant; or pick one directly.
        let i = exec(&mut e, json!({"command": "create_instance", "component": set_id, "variant": {"size": "lg"}})).unwrap();
        let inst = i["id"].as_str().unwrap().to_string();
        assert_eq!(e.document().node(inst.parse().unwrap()).unwrap().props.component_id, Some("1:6".parse().unwrap()));

        // Override the label, then switch variants: the override survives.
        let label = e.document().node(inst.parse().unwrap()).unwrap().children[0].to_string();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": label, "characters": "Comprar"}]})).unwrap();
        exec(&mut e, json!({"command": "set_variant", "ids": [inst.clone()], "properties": {"size": "md", "state": "hover"}})).unwrap();
        let doc = e.document();
        let n = doc.node(inst.parse().unwrap()).unwrap();
        assert_eq!(n.props.component_id, Some("1:4".parse().unwrap()));
        assert_eq!(n.props.fills, doc.node("1:4".parse().unwrap()).unwrap().props.fills);
        assert_eq!(doc.node(n.children[0]).unwrap().props.characters, "Comprar");

        // Closest match when an exact combination doesn't exist (hover+lg).
        exec(&mut e, json!({"command": "set_variant", "ids": [inst.clone()], "properties": {"size": "lg"}})).unwrap();
        assert_eq!(e.document().node(inst.parse().unwrap()).unwrap().props.component_id, Some("1:6".parse().unwrap()));

        let err = exec(&mut e, json!({"command": "set_variant", "ids": [inst], "properties": {"size": "xl"}})).unwrap_err().to_string();
        assert!(err.contains("available: md, lg") || err.contains("available: lg, md"), "{err}");
    }

    #[test]
    fn component_properties_text_boolean_swap() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "COMPONENT", "name": "Star", "width": 16, "height": 16, "fills": ["#FFCD29"]},
            {"type": "COMPONENT", "name": "Heart", "x": 40, "width": 16, "height": 16, "fills": ["#F24822"]},
        ]})).unwrap();
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "COMPONENT", "ref": "card", "name": "Card", "y": 100, "width": 200, "height": 80,
            "children": [
                {"type": "INSTANCE", "name": "Icon", "component_id": "1:2"},
                {"type": "TEXT", "name": "Title", "characters": "Título", "x": 24},
                {"type": "RECTANGLE", "name": "Badge", "x": 180, "width": 12, "height": 12}
            ]}]})).unwrap();
        let card = e.document().find_by_name("Card").unwrap().to_string();
        for (name, kind, layer) in [("Title", "TEXT", "Title"), ("Show badge", "BOOLEAN", "Badge"), ("Icon", "INSTANCE_SWAP", "Icon")] {
            exec(&mut e, json!({"command": "add_component_property", "component": card, "name": name, "type": kind, "layer": layer})).unwrap();
        }
        let err = exec(&mut e, json!({"command": "add_component_property", "component": card, "name": "X", "type": "TEXT", "layer": "Badge"})).unwrap_err().to_string();
        assert!(err.contains("TEXT layer"), "{err}");

        let inst = exec(&mut e, json!({"command": "create_instance", "component": card, "x": 300,
            "properties": {"Title": "Favoritos", "Show badge": false, "Icon": "1:3"}})).unwrap()["id"].as_str().unwrap().to_string();
        let values = instance_property_values(e.document(), inst.parse().unwrap());
        assert_eq!(values["Title"], "Favoritos");
        assert_eq!(values["Show badge"], false);
        assert_eq!(values["Icon"], "1:3");

        // The swapped icon mirrors Heart (red), and follows Heart's changes.
        let icon = e.document().node(inst.parse().unwrap()).unwrap().children[0];
        assert_eq!(e.document().node(icon).unwrap().props.fills, e.document().node("1:3".parse().unwrap()).unwrap().props.fills);
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": "1:3", "fills": ["#9747FF"]}]})).unwrap();
        assert_eq!(e.document().node(icon).unwrap().props.fills[0], fg_model::Paint::solid("#9747FF".parse().unwrap()));

        // Main component edits still propagate; property values stay.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": card, "corner_radius": 12}]})).unwrap();
        let n = e.document().node(inst.parse().unwrap()).unwrap();
        assert_eq!(n.props.corner_radius, 12.0);
        let values = instance_property_values(e.document(), inst.parse().unwrap());
        assert_eq!((values["Title"].as_str(), values["Show badge"].as_bool()), (Some("Favoritos"), Some(false)));

        let tree = exec(&mut e, json!({"command": "get_tree"})).unwrap();
        assert!(tree.as_str().unwrap().contains("props={"), "{tree}");
        let err = exec(&mut e, json!({"command": "set_component_properties", "ids": [inst], "properties": {"Nope": 1}})).unwrap_err().to_string();
        assert!(err.contains("available: Title, Show badge, Icon"), "{err}");
    }

    #[test]
    fn render_returns_png() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "width": 200, "height": 100, "fills": ["#0D99FF"]}]})).unwrap();
        let r = e.execute(serde_json::from_value(json!({"command": "render", "id": "1:2"})).unwrap(), "agent").unwrap();
        match r {
            Response::Image { png, width, height } => {
                assert_eq!((width, height), (200, 100));
                assert_eq!(&png[1..4], b"PNG");
            }
            _ => panic!("expected image"),
        }
    }
    #[test]
    fn mixed_text_styles() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "TEXT", "characters": "Hello world"}]})).unwrap();
        let id = r["created"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(r["created"][0]["name"], "Hello world", "text layers are named after their content");
        let props = |e: &Engine| e.document().get(id.parse().unwrap()).unwrap().props.clone();
        let w0 = props(&e).width;
        exec(&mut e, json!({"command": "set_text_style", "ids": [id], "start": 6, "end": 11, "style": {"font_weight": 700, "font_size": 32}})).unwrap();
        let p = props(&e);
        assert_eq!(p.text_style_ranges.len(), 1);
        assert_eq!((p.text_style_ranges[0].start, p.text_style_ranges[0].end), (6, 11));
        assert!(p.height > 30.0 && p.width > w0, "auto-size follows the bigger range");
        // Editing the text moves the range; the name follows the content.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": id, "characters": "Oh, Hello world!"}]})).unwrap();
        let p = props(&e);
        assert_eq!((p.text_style_ranges[0].start, p.text_style_ranges[0].end), (10, 16), "\"!\" typed after the bold word is bold");
        assert_eq!(p.name, "Oh, Hello world!");
        // Whole-text style becomes the layer's own and clears the overrides it covers.
        exec(&mut e, json!({"command": "set_text_style", "ids": [id], "style": {"font_size": 20}})).unwrap();
        let p = props(&e);
        assert_eq!(p.font_size, 20.0);
        assert_eq!(p.text_style_ranges[0].style.font_size, None);
        assert_eq!(p.text_style_ranges[0].style.font_weight, Some(700));
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(props(&e).text_style_ranges[0].style.font_size, Some(32.0));
        // Invalid ranges from agents are cleaned up.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": id, "text_style_ranges": [{"start": 3, "end": 99, "italic": true}, {"start": 0, "end": 2, "font_weight": 400}]}]})).unwrap();
        let p = props(&e);
        assert_eq!(p.text_style_ranges.len(), 1);
        assert_eq!((p.text_style_ranges[0].start, p.text_style_ranges[0].end), (3, 16));
        assert!(exec(&mut e, json!({"command": "set_text_style", "ids": [id], "start": 5, "end": 2, "style": {"italic": true}})).is_err());
    }

    fn node_props(e: &Engine, id: &str) -> fg_model::Props {
        e.document().get(id.parse().unwrap()).unwrap().props.clone()
    }

    #[test]
    fn variables_modes_and_aliases() {
        let mut e = Engine::new(Document::new(1));
        let c = exec(&mut e, json!({"command": "set_variable_collection", "name": "Theme", "modes": ["Light", "Dark"]})).unwrap();
        assert_eq!(c["modes"].as_array().unwrap().len(), 2);
        exec(&mut e, json!({"command": "set_variables", "collection": "Theme", "variables": [
            {"name": "blue", "type": "COLOR", "values": {"*": "#0000FF"}},
            {"name": "color/bg", "type": "COLOR", "values": {"Light": "#FFFFFF", "Dark": {"alias": "blue"}}},
            {"name": "space/md", "type": "FLOAT", "values": {"Light": 12}},
        ]}))
        .unwrap();
        exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "ref": "f", "layout_mode": "VERTICAL",
            "children": [{"type": "RECTANGLE", "ref": "r"}]}]}))
        .unwrap();
        let (f, r) = ("1:8", "1:9");
        exec(&mut e, json!({"command": "bind_variable", "ids": [r], "field": "fills.0", "variable": "color/bg"})).unwrap();
        exec(&mut e, json!({"command": "bind_variable", "ids": [f], "field": "item_spacing", "variable": "space/md"})).unwrap();
        let hex = |e: &Engine| serde_json::to_value(&node_props(e, r).fills[0]).unwrap()["color"].as_str().unwrap().to_string();
        assert_eq!(hex(&e), "#FFFFFF");
        assert_eq!(node_props(&e, f).item_spacing, 12.0);
        // The frame switches to Dark: the alias resolves to blue.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": f, "explicit_variable_modes": {"Theme": "Dark"}}]})).unwrap();
        assert_eq!(hex(&e), "#0000FF");
        let modes = node_props(&e, f).explicit_variable_modes;
        assert!(modes.keys().all(|k| k.parse::<fg_model::NodeId>().is_ok()), "names normalized to ids: {modes:?}");
        // Changing the variable updates bound layers; undo restores both.
        exec(&mut e, json!({"command": "set_variables", "variables": [{"id": "blue", "values": {"*": "#00FF00"}}]})).unwrap();
        assert_eq!(hex(&e), "#00FF00");
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(hex(&e), "#0000FF");
        // Wrong types are rejected.
        assert!(exec(&mut e, json!({"command": "bind_variable", "ids": [r], "field": "visible", "variable": "space/md"})).is_err());
        assert!(exec(&mut e, json!({"command": "set_variables", "variables": [{"id": "blue", "values": {"*": 3}}]})).is_err());
        assert!(exec(&mut e, json!({"command": "set_variables", "variables": [{"id": "blue", "values": {"*": {"alias": "color/bg"}}}]})).is_err(), "alias loop");
        // Setting the property directly detaches it.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": f, "item_spacing": 30}]})).unwrap();
        assert!(!node_props(&e, f).bound_variables.contains_key("item_spacing"));
        exec(&mut e, json!({"command": "set_variables", "variables": [{"id": "space/md", "values": {"*": 4}}]})).unwrap();
        assert_eq!(node_props(&e, f).item_spacing, 30.0);
        // Deleting the collection keeps the values and drops the links.
        exec(&mut e, json!({"command": "delete_assets", "ids": ["Theme"]})).unwrap();
        assert!(e.document().assets().is_empty());
        assert!(node_props(&e, r).bound_variables.is_empty() && node_props(&e, f).explicit_variable_modes.is_empty());
        assert_eq!(hex(&e), "#0000FF");
    }

    #[test]
    fn styles_apply_update_detach_and_save() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "set_styles", "styles": [
            {"type": "PAINT", "name": "Brand/Primary", "paints": ["#0D99FF"]},
            {"type": "TEXT", "name": "Heading", "font_size": 32, "font_weight": 700},
            {"type": "EFFECT", "name": "Shadow", "effects": [{"type": "DROP_SHADOW", "color": "#00000040", "offset": {"x": 0, "y": 4}, "radius": 8}]},
        ]}))
        .unwrap();
        let ids: Vec<String> = r["ids"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "fill_style_id": ids[0], "effect_style_id": ids[2]},
            {"type": "TEXT", "characters": "Hi", "text_style_id": ids[1]},
        ]}))
        .unwrap();
        let (rect, text) = ("1:5", "1:6");
        assert_eq!(node_props(&e, rect).effects.len(), 1);
        let t = node_props(&e, text);
        assert_eq!((t.font_size, t.font_weight), (32.0, 700));
        assert!(t.height > 30.0, "text re-measured: {}", t.height);
        // Editing the style updates its layers.
        exec(&mut e, json!({"command": "set_styles", "styles": [{"id": "Brand/Primary", "paints": ["#FF0000"]}]})).unwrap();
        assert_eq!(serde_json::to_value(&node_props(&e, rect).fills).unwrap(), json!([{"type": "SOLID", "color": "#FF0000"}]));
        // A text style only goes on text; paint styles only in paint slots.
        assert!(exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": rect, "text_style_id": ids[1]}]})).is_err());
        assert!(exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": rect, "fill_style_id": ids[2]}]})).is_err());
        // set_text_style on the whole layer detaches the text style.
        exec(&mut e, json!({"command": "set_text_style", "ids": [text], "style": {"font_size": 12}})).unwrap();
        assert_eq!(node_props(&e, text).text_style_id, None);
        // from_node copies a layer's values.
        let r = exec(&mut e, json!({"command": "set_styles", "styles": [{"type": "TEXT", "name": "Small", "from_node": text}]})).unwrap();
        let listed = exec(&mut e, json!({"command": "list_styles"})).unwrap();
        let small = listed["styles"].as_array().unwrap().iter().find(|s| s["id"] == r["ids"][0]).unwrap().clone();
        assert_eq!((small["type"].as_str(), small["font_size"].as_f64()), (Some("TEXT"), Some(12.0)));
        // Styles survive saving and loading.
        let back = Document::from_bytes(&e.document().to_bytes(), 1).unwrap();
        assert_eq!(back.assets().len(), 4);
        assert_eq!(back.to_json(), e.document().to_json());
    }

    #[test]
    fn instances_resolve_variables_in_their_own_mode() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "set_variable_collection", "name": "Theme", "modes": ["Light", "Dark"]})).unwrap();
        exec(&mut e, json!({"command": "set_variables", "collection": "Theme", "variables": [
            {"name": "bg", "type": "COLOR", "values": {"Light": "#FFFFFF", "Dark": "#000000"}}]})).unwrap();
        let c = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "COMPONENT", "ref": "c", "children": [{"type": "RECTANGLE", "ref": "r"}]}]})).unwrap();
        let comp = c["created"][0]["id"].as_str().unwrap().to_string();
        let rect = c["created"][0]["children"][0]["id"].as_str().unwrap().to_string();
        exec(&mut e, json!({"command": "bind_variable", "ids": [rect], "field": "fills.0", "variable": "bg"})).unwrap();
        let f = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "explicit_variable_modes": {"Theme": "Dark"},
            "children": [{"type": "INSTANCE", "component_id": comp}]}]})).unwrap();
        let inst = f["created"][0]["children"][0]["id"].as_str().unwrap().to_string();
        let inner = e.document().get(inst.parse().unwrap()).unwrap().children[0];
        let color = |e: &Engine, id: fg_model::NodeId| serde_json::to_value(&e.document().get(id).unwrap().props.fills[0]).unwrap()["color"].clone();
        assert_eq!(color(&e, inner), json!("#000000"));
        assert_eq!(color(&e, rect.parse().unwrap()), json!("#FFFFFF"));
        // Editing the component keeps the instance in its mode.
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": rect, "width": 50}]})).unwrap();
        assert_eq!(color(&e, inner), json!("#000000"));
        assert_eq!(e.document().get(inner).unwrap().props.width, 50.0);
    }

    fn bx(e: &Engine, id: &str) -> (f64, f64, f64, f64) {
        let p = node_props(e, id);
        (p.x, p.y, p.width, p.height)
    }

    #[test]
    fn constraints_follow_frame_and_instance_resizes() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "width": 100, "height": 100, "children": [
            {"type": "RECTANGLE", "x": 10, "y": 10, "width": 20, "height": 20, "constraints": {"horizontal": "MAX", "vertical": "STRETCH"}},
            {"type": "RECTANGLE", "x": 40, "y": 40, "width": 20, "height": 20, "constraints": {"horizontal": "SCALE", "vertical": "CENTER"}},
            {"type": "RECTANGLE", "x": 0, "y": 0, "width": 10, "height": 10}]}]})).unwrap();
        let f = r["created"][0]["id"].as_str().unwrap().to_string();
        let kids: Vec<String> = r["created"][0]["children"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": f, "width": 200, "height": 150}]})).unwrap();
        assert_eq!(bx(&e, &kids[0]), (110.0, 10.0, 20.0, 70.0));
        assert_eq!(bx(&e, &kids[1]), (80.0, 65.0, 40.0, 20.0));
        assert_eq!(bx(&e, &kids[2]), (0.0, 0.0, 10.0, 10.0));
        exec(&mut e, json!({"command": "undo"})).unwrap();
        assert_eq!(bx(&e, &kids[0]), (10.0, 10.0, 20.0, 20.0));

        // An instance resized: its layers follow the constraints, and stay there after component edits.
        let c = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "COMPONENT", "width": 100, "height": 40, "children": [
            {"type": "RECTANGLE", "x": 80, "y": 10, "width": 10, "height": 10, "constraints": {"horizontal": "MAX", "vertical": "MIN"}}]}]})).unwrap();
        let comp = c["created"][0]["id"].as_str().unwrap().to_string();
        let crect = c["created"][0]["children"][0]["id"].as_str().unwrap().to_string();
        let i = exec(&mut e, json!({"command": "create_instance", "component": comp})).unwrap();
        let inst = i["created"][0]["id"].as_str().or(i["id"].as_str()).map(String::from).unwrap_or_else(|| panic!("{i}"));
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": inst, "width": 300}]})).unwrap();
        let inner = e.document().get(inst.parse().unwrap()).unwrap().children[0].to_string();
        assert_eq!(bx(&e, &inner).0, 280.0);
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": crect, "height": 15}]})).unwrap();
        assert_eq!((bx(&e, &inner).0, bx(&e, &inner).3), (280.0, 15.0));
        assert!(node_props(&e, &inner).overridden.is_empty(), "constraints aren't overrides");
    }

    #[test]
    fn auto_layout_wrap_and_min_max() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "layout_mode": "HORIZONTAL", "layout_wrap": "WRAP",
            "width": 100, "layout_sizing_vertical": "HUG", "item_spacing": 10, "counter_axis_spacing": 5, "children": [
            {"type": "RECTANGLE", "width": 40, "height": 20},
            {"type": "RECTANGLE", "width": 40, "height": 30},
            {"type": "RECTANGLE", "width": 40, "height": 20}]}]})).unwrap();
        let f = r["created"][0]["id"].as_str().unwrap().to_string();
        let kids: Vec<String> = r["created"][0]["children"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(bx(&e, &kids[1]), (50.0, 0.0, 40.0, 30.0));
        assert_eq!(bx(&e, &kids[2]), (0.0, 35.0, 40.0, 20.0), "third wraps below the tallest of row 1");
        assert_eq!(bx(&e, &f).3, 55.0);

        // FILL children share space but respect max_width; the frame respects min_width.
        let r = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "FRAME", "layout_mode": "HORIZONTAL", "width": 300, "height": 20, "children": [
            {"type": "RECTANGLE", "height": 20, "layout_sizing_horizontal": "FILL", "max_width": 50},
            {"type": "RECTANGLE", "height": 20, "layout_sizing_horizontal": "FILL"}]},
            {"type": "FRAME", "layout_mode": "VERTICAL", "layout_sizing_horizontal": "HUG", "layout_sizing_vertical": "HUG", "min_width": 120, "children": [
            {"type": "RECTANGLE", "width": 10, "height": 10}]}]})).unwrap();
        let a = r["created"][0]["children"][0]["id"].as_str().unwrap().to_string();
        let b = r["created"][0]["children"][1]["id"].as_str().unwrap().to_string();
        assert_eq!((bx(&e, &a).2, bx(&e, &b).2, bx(&e, &b).0), (50.0, 250.0, 50.0));
        let hug = r["created"][1]["id"].as_str().unwrap().to_string();
        assert_eq!((bx(&e, &hug).2, bx(&e, &hug).3), (120.0, 10.0));
    }

    #[test]
    fn resizing_a_group_scales_its_children() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "ref": "a", "x": 0, "y": 0, "width": 50, "height": 50},
            {"type": "RECTANGLE", "ref": "b", "x": 50, "y": 50, "width": 50, "height": 50}]})).unwrap();
        let g = exec(&mut e, json!({"command": "group_nodes", "ids": ["1:2", "1:3"]})).unwrap();
        let g = g["id"].as_str().map(String::from).unwrap_or_else(|| panic!("{g}"));
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": g, "width": 200}]})).unwrap();
        assert_eq!(bx(&e, &g).2, 200.0);
        assert_eq!(bx(&e, "1:3").0, 100.0);
    }

    #[test]
    fn line_height_per_range_and_auto() {
        let mut e = Engine::new(Document::new(1));
        let r = exec(&mut e, json!({"command": "create_nodes", "nodes": [{"type": "TEXT", "characters": "one\ntwo"}]})).unwrap();
        let id = r["created"][0]["id"].as_str().unwrap().to_string();
        let h0 = node_props(&e, &id).height;
        exec(&mut e, json!({"command": "set_text_style", "ids": [id], "start": 4, "end": 7, "style": {"line_height": 60}})).unwrap();
        assert_eq!(node_props(&e, &id).height, h0 / 2.0 + 60.0);
        exec(&mut e, json!({"command": "set_text_style", "ids": [id], "style": {"line_height": null}})).unwrap();
        let p = node_props(&e, &id);
        assert_eq!((p.height, p.line_height, p.text_style_ranges.len()), (h0, None, 0));
    }

    #[test]
    fn boolean_box_fits_the_result() {
        let mut e = Engine::new(Document::new(1));
        exec(&mut e, json!({"command": "create_nodes", "nodes": [
            {"type": "RECTANGLE", "x": 10, "y": 10, "width": 100, "height": 100},
            {"type": "RECTANGLE", "x": 60, "y": 0, "width": 200, "height": 200}]})).unwrap();
        let r = exec(&mut e, json!({"command": "boolean_operation", "ids": ["1:2", "1:3"], "operation": "SUBTRACT"})).unwrap();
        let b = r["id"].as_str().unwrap().to_string();
        assert_eq!(bx(&e, &b), (10.0, 10.0, 50.0, 100.0));
        // Children keep their place on the page.
        let base = e.document().page_bounds("1:2".parse().unwrap()).unwrap();
        assert_eq!((base.x0, base.y0, base.width()), (10.0, 10.0, 100.0));
        exec(&mut e, json!({"command": "update_nodes", "updates": [{"id": b, "boolean_operation": "UNION"}]})).unwrap();
        assert_eq!(bx(&e, &b), (10.0, 0.0, 250.0, 200.0));
    }
}
