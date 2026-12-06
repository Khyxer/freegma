# Phase 0: render spike (2026-12-06)

Machine: Intel Alder Lake UHD (integrated GPU), 8 threads, KDE Plasma on Wayland.
Rust 1.100.1, `gpui-pre` 0.3.15 (Zed snapshot), `vello_cpu` 0.4, `vello` 0.12 (wgpu 30).

## Questions and answers

| Question | Answer |
|---|---|
| Does GPUI run here? | Yes. Wayland + wgpu/Vulkan; the first build compiled cleanly. |
| Can GPUI embed an external GPU texture on Linux? | No. `paint_surface` is macOS-only, so there is no zero-copy path without forking GPUI. |
| Can GPUI's own primitives draw the canvas? | Only small scenes: 10k quads ≈ 33–60 ms/frame. Not viable. |
| Engine renderer → image → GPUI? | Full-frame redraws don't scale (100k nodes ≈ 85–125 ms). **With tile caching: 60 fps while panning at 100k nodes.** |
| Headless (no window, no GPU)? | Yes. `fg render` uses Vello CPU: 10k nodes → PNG in 19 ms. |
| Web? | `fg-render` and the whole GPUI app pass `cargo check` for `wasm32-unknown-unknown` (GPUI ships a web backend). Not yet run in a browser. |

## Benchmarks

Viewport 1128×1080 device px. Worst case: the whole document is visible at
once (zoom to fit, tiny shapes). Values are the average over 3 s of continuous animation.

| Motion | Backend | 1k | 10k | 100k |
|---|---|---|---|---|
| Pan | GPUI native | 60 fps | 14 fps | 0 fps |
| Pan | Vello CPU full frame | 53 fps | 29 fps | 7 fps |
| Pan | **Vello CPU tiles** | **60 fps** | **60 fps** | **60 fps** |
| Zoom | GPUI native | 60 fps | 26 fps | 0 fps |
| Zoom | Vello CPU full frame | 58 fps | 45 fps | 7 fps |
| Zoom | **Vello CPU tiles** | **58 fps** | **59 fps** | **50 fps** (73 ms worst spike) |

Offscreen (`fg bench`, 1600×900), per full frame:

| Nodes | CPU 1 thread | CPU 7 threads | Vello GPU (compute) + readback |
|---|---|---|---|
| 1k | 5.3 ms | 1.9 ms | 11.6 ms |
| 10k | 30.7 ms | 17.8 ms | 30.6 ms |
| 100k | 200 ms | 129 ms | 107 ms |

Readback costs about 1.8 ms. On this iGPU, Vello GPU only beats the CPU above about 50k visible nodes.

## Decisions

1. **The canvas is rendered by our engine, not by GPUI.** GPUI draws the UI chrome.
2. **Tile cache** (512 px tiles, zoom quantized to √2 levels, 8 ms rasterization
   budget per frame, fallback to other levels while missing tiles render).
   Pan cost no longer depends on document size.
3. **Vello CPU is the default rasterizer**: deterministic, no GPU drivers, the same
   code path for desktop, headless agents and wasm. Vello GPU stays as an option
   behind the `gpu` feature for later (e.g. rasterizing tiles on the GPU).
4. Stay on `gpui-pre` (crates.io snapshot used by gpui-component) and pin exact versions.

## Known gaps (Phase 1)

- Tiles are rasterized on the UI thread. Move them to worker threads so a single
  heavy tile can't cause a hitch (the 73 ms spike).
- Culling is a linear scan per tile. Add a spatial index (R-tree / BVH).
- Level of detail: skip or merge sub-pixel shapes when zoomed far out.
- Invalidation drops the whole cache on any document change. Track dirty
  regions per edit instead.
- Canvas pan should snap to device pixels (already done for tiles).
- Bundle Inter (OFL) as the UI font. Currently the system Noto Sans.
