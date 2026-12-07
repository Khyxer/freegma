# Phase 1: core model, command API and agents (2026-12-06)

## Data flow

```
 UI (GPUI) ─┐
 live socket ┼─▶ fg-api Engine::execute(Command, author) ─▶ fg-model Document::apply(Op) ─▶ inverse ops
 MCP / CLI ──┘          │                                        (undo / rollback / future sync)
                        └─▶ fg-render (tiles, export PNG, text measure)
```

- **One door.** Every change, from a mouse drag to an agent batch, is a `Command` run by the
  `Engine` (`crates/fg-api/src/engine.rs`). So agents can do everything the UI does.
- **Ops are invertible.** `Document::apply` returns the inverse ops. Transactions roll back
  atomically on error, so a failed request changes nothing.
- **Undo is per author.** The user's Ctrl+Z never undoes an agent's change, and the reverse
  holds too. Continuous gestures (drag, nudge) merge into one undo step (`execute_merged`).
- **Activity log.** Each committed change records author + touched nodes. The canvas outlines
  layers an agent just changed (purple, with the agent's name) for 2.5 s.

## Model (`fg-model`)

- Ids are `client:seq` (`"1:23"`): readable for agents and collision-free once multiplayer
  hands out client ids. All sessions currently use client 1 (single writer).
- Properties are defined once in a macro (`props.rs`) that generates `Props`, `PropsPatch` with
  inverse patches, and the JSON schema (doc comments become agent-facing descriptions).
- Colors are hex strings. A bare color is accepted as a solid paint (`"fills": ["#0D99FF"]`).
- File format `.fgm`: JSON, nodes in pre-order, only non-default properties written.

## API (`fg-api`)

- `create_nodes` takes nested trees; `ref` + `"$ref"` link nodes within one request.
- `get_tree` (text) is a compact outline that lists only non-default properties, to keep
  token usage low. `get_nodes` returns every property that applies.
- Unknown fields are errors (`unknown field 'widht', expected one of ... width ...`).
- `render` returns a PNG (Vello CPU, no GPU needed).

## Agents (`fg-mcp`, `fg-cli`, `fg-app/live.rs`)

- Live: the app listens on `$XDG_RUNTIME_DIR/freegma/live.sock` (newline-delimited JSON, see
  `fg-api/src/live.rs`); commands run on the UI thread.
- Headless: `fg mcp --file x.fgm` runs its own Engine and saves after each change.
- `tools/list` is about 17 KB.

## Text

Parley lays out the text and Vello CPU draws the glyphs. The same layout drives auto-size
(`WIDTH_AND_HEIGHT` / `HEIGHT` / `NONE`), so the box always matches the rendered text. Inter is
bundled (default family); other families come from the system, with sans-serif as fallback.

## Visual editing (added the same day)

- Tools: V move · F frame · R rectangle · O ellipse · T text · H hand (floating toolbar).
  Drag to create (Shift = square); a click creates 100×100. New shapes go inside the deepest
  frame under the cursor.
- Selection: click, Shift+click, Ctrl/double-click for deep select, marquee, Esc goes to the
  parent, Enter goes into children or edits text.
- 8 resize handles, also on rotated layers (the opposite side stays fixed; Shift keeps the
  ratio). Resizing text switches it to auto-height or fixed.
- Properties panel is editable (`text_field.rs`, IME-capable, adapted from GPUI's input
  example): name, X/Y/W/H, rotation, opacity, radius, clip, fills/strokes (+/−, hex), stroke
  weight/align, and text font/size/weight/line height/letter spacing/align/sizing.
- In-canvas text editing (`text_edit.rs`) edits the real node, so the text shown is the final
  render. Caret, selection, word and line navigation come from Parley; one undo step per editing
  session; leaving an empty text deletes it.
- Inter (OFL) is bundled for the canvas (variable font, all weights) and the UI.
- Tile cache invalidates only tiles overlapping the old and new bounds of changed nodes
  (`Document::changed_since` change log).
- Agent presence: pills on the canvas show connected agents ("editing" while they change
  things); clicking one jumps to what it last touched.

## Performance and editing round 2

- `Document` uses persistent collections (`imbl`): cloning a 100k-node document costs
  about 0.1 µs, and edits while snapshots are alive cost about 0.26 µs each.
- Tiles are rasterized by a worker pool (one single-threaded Vello CPU renderer per thread)
  from document snapshots. Tiles touched by an edit stay on screen as "stale" until replaced
  (no flicker), and are re-rendered on the UI thread within a 6 ms budget, so edits show in
  the same frame. Workers wake the UI when tiles are ready; there are no busy frame loops.
- Fixed an O(n²) transaction cost: creating 100k nodes went from 12.7 s to 1.3 s.
- Layers panel is virtualized (`uniform_list`) with collapsible containers; selected layers
  are revealed automatically.
- New API commands (and MCP tools): `duplicate_nodes`, `group_nodes` (GROUP or FRAME),
  `ungroup_nodes`. Groups always hug their children (refit after every change, undoable) and
  disappear when emptied.
- App: Ctrl+C / Ctrl+X / Ctrl+V (Freegma clipboard format = `create_nodes` specs; plain text
  pastes as a text layer), Ctrl+D, Ctrl+G, Ctrl+Shift+G, Ctrl+Alt+G (wrap in frame).
- Snapping with red smart guides when moving, creating and resizing (edges and centers of
  visible siblings and of the parent frame). Hold Ctrl to disable snapping.

Note for testing: KWin stops delivering frames while the session is locked (and to hidden
windows), so the app intentionally doesn't render then.

## Auto layout

- Properties use Figma's plugin-API names, so agents already know them. On frames:
  `layout_mode`, `item_spacing`, `padding_*`, `primary_axis_align_items`,
  `counter_axis_align_items`. On every layer: `layout_sizing_horizontal/vertical`
  (FIXED/HUG/FILL) and `layout_positioning` (AUTO/ABSOLUTE).
- The engine re-runs layout after every mutating command (`relayout` in
  `fg-api/src/engine.rs`): children first (hug sizes), then the frame, then children again
  when FILL changed their size. Results are ordinary undoable x/y/width/height ops.
- Text with FILL width re-wraps and gets its height re-measured.
- UI: panel section (direction, gap, padding, distribute, align, W/H sizing), Shift+A
  (infers direction and spacing; wraps a multi-selection in a hugging frame), and dragging
  inside an auto layout frame reorders with an insertion line.
- Other additions: multi-selection resize (scales within the union box) and Alt+drag to
  duplicate.

## Components and instances

- `COMPONENT` (main) and `INSTANCE` node types. Instance children are real nodes that point
  at the node they mirror (`component_source`). The instance root points at its component
  (`component_id`; changing it swaps the instance).
- Editing a layer inside an instance records the changed properties in `overridden`. After
  any change to a main component, all its instances sync in the same transaction: every
  non-overridden property, added/removed layers and their order. Changes propagate through
  nested components (inner component → instance inside an outer main → outer instances).
- The instance root keeps its own placement (x, y, rotation, sizing in its parent).
  Auto-sized text inside instances re-measures itself, so overridden labels fit.
- Instance structure is protected: adding, deleting, moving or grouping layers inside an
  instance fails with an explanation (edit the main component, hide the layer, or detach).
- API/MCP: `create_component`, `create_instance` (also `{"type":"INSTANCE","component_id":…}`
  in create_nodes), `detach_instance`, `reset_overrides`. In `get_tree`, instance layers list
  only their differences from the main component, which saves agents a lot of tokens.
- App: purple components/instances (layers, selection, labels), main component and instance
  panel sections (Create instance / Go to main / Reset / Detach), Ctrl+Alt+K, Ctrl+Alt+B, and
  top-level frame names drawn on the canvas.

## Variants

- `COMPONENT_SET` holds variant COMPONENTs whose names encode properties
  (`"size=lg, state=hover"`, the Figma convention). The set's options are the union of
  properties and values (`fg-api/src/variants.rs`).
- `combine_as_variants` wraps sibling components in a set (naming any that don't follow the
  convention). `create_instance` accepts a set plus `variant: {...}`. `set_variant` switches
  instances by property values, picking the closest variant when the exact combination
  doesn't exist; unknown properties/values return the available ones.
- Swapping (variant change or `component_id` update) reuses instance layers with the same name
  and type, so overrides survive. Variant instances are named after their set.
- get_tree shows `variant={…}` on instances and `options={…}` on sets; get_nodes adds
  `variant_properties` / `variant_options`.
- App: dashed purple outline around sets, Variant section with clickable values on instances,
  set summary with "Add variant", "Combine as variants" for multi-selected components, and
  truncated layer names.

## Assets panel and component properties

- Assets tab (Alt+2) lists components and sets from every page, with thumbnails from our
  renderer (re-rendered only when their subtree changed) and search. Click places an instance
  at the view center; drag drops it at the cursor (inside the frame under it).
- Component properties (`component_properties` on a COMPONENT or COMPONENT_SET): TEXT (layer
  text), BOOLEAN (layer visibility), INSTANCE_SWAP (nested instance's component), bound to
  layers by name. Values on instances are plain overrides of the bound layers. API/MCP:
  `add_component_property`, `remove_component_property`, `set_component_properties`,
  `create_instance {properties}`. get_tree shows `props={…}`.
- Swapped nested instances sync from their new component and keep their layer name.

## Next

- Distance labels while moving; wrap in auto layout frames; min/max sizes.
- Assets panel to drag instances in, component properties (text/boolean/instance swap), images (needs a zipped .fgm with assets), gradients, effects.
- Agent proposals: an agent can work on a draft branch the user accepts or rejects.
