# vendor

`gpui_platform_windows` 0.3.0 from crates.io (Apache-2.0, Zed Industries), with one change in
`src/platform.rs`:

GPUI repaints every window on every vertical blank, even when nothing changed. On a 144 Hz display
an empty window costs about 3 % of a core. `begin_vsync_thread` now waits an extra 50 ms per pass
unless the window is focused or under the pointer and there was input within the last second.

Drop this folder and the `[patch.crates-io]` entry once GPUI stops repainting idle windows.
