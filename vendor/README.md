# vendor

Two GPUI crates from crates.io, version 0.3.0 (Apache-2.0, Zed Industries), with small changes.
Each change is marked `hardware-r:` in the source.

## gpui_platform_windows

GPUI repaints every window on every vertical blank, even when nothing changed. On a 144 Hz display
an empty window costs about 3 % of a core. `begin_vsync_thread` in `src/platform.rs` now waits an
extra 50 ms per pass unless the window is focused or under the pointer and there was input within
the last second.

## gpui_renderer_d3d11

- `src/directx_devices.rs`: draws with WARP, the CPU rasterizer in Windows, and without driver
  worker threads. A graphics driver takes more memory than the rest of the program, and a window
  that repaints once a second does not need one. Hardware adapters remain the fallback.
- `src/directx_atlas.rs`: 512 px glyph atlas instead of 1024.
- `src/directx_renderer.rs`: two swap chain buffers instead of three.

Drop a folder and its `[patch.crates-io]` entry once GPUI makes the change unnecessary.
