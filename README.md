# Freegma

Free, local-first, agent-native design tool. Rust + GPUI.

```
crates/
  fg-model    document tree, invertible ops, file format (.fgm, JSON)
  fg-render   canvas renderer (Vello CPU) + text layout (Parley)
  fg-api      command API: the only way to read/change a document (UI, agents, CLI)
  fg-mcp      MCP server over fg-api (live or headless backend)
  fg-cli      `fg`: headless commands and the MCP server entry point
  fg-app      `freegma`: desktop app (GPUI) + live socket for agents
```

## Run

```sh
cargo build --release
./target/release/freegma design.fgm          # desktop app (Ctrl+S saves to design.fgm)
```

Tools: V move · F frame · R rectangle · O ellipse · T text · H hand.
Canvas: wheel pans · Ctrl+wheel zooms · middle-drag / Space+drag pans · click selects
(Ctrl+click or double-click goes deep, Shift+click adds, drag on empty canvas = marquee) ·
drag moves · handles resize (Shift keeps ratio) · arrows nudge (Shift = 10px) · Enter edits
text / enters a frame · Esc selects the parent · Delete · Ctrl+Z / Ctrl+Shift+Z · Ctrl+S ·
Shift+1 fit · Shift+0 100% · Ctrl+= / Ctrl+- zoom · Ctrl+C/X/V · Ctrl+D duplicate ·
Ctrl+G group · Ctrl+Shift+G ungroup · Ctrl+Alt+G wrap in frame · Shift+A auto layout ·
Ctrl+Alt+K create component · Ctrl+Alt+B detach instance · hold Ctrl to disable snapping.

## Agents (MCP)

Two backends, same tools:

```sh
fg mcp --live                 # drives the open app: changes appear live, highlighted per agent
fg mcp --file design.fgm      # edits a file without the app (skills, CI, servers)
```

Claude Code:

```sh
claude mcp add freegma -- /path/to/target/release/fg mcp --live
```

Tools: `get_document`, `get_tree`, `get_nodes`, `find_nodes`, `create_nodes` (nested trees,
`$refs`), `update_nodes`, `delete_nodes`, `move_nodes`, `create_page`, `set_current_page`,
`duplicate_nodes`, `group_nodes`, `ungroup_nodes`, `create_component`, `create_instance`,
`detach_instance`, `reset_overrides`, `combine_as_variants`, `set_variant`, `get_selection`, `set_selection`, `batch` (atomic), `undo`/`redo` (per author), `render` (PNG).

## Scripting without MCP

```sh
fg exec design.fgm '{"command":"get_tree"}'
fg exec --live '{"command":"create_nodes","nodes":[{"type":"FRAME","width":320,"height":200}]}'
fg render design.fgm out.png --node 1:2 --scale 2
```

See `docs/phase-0.md` for the renderer spike and `docs/phase-1.md` for the core architecture.
