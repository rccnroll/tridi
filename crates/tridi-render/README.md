# tridi-render

The OpenGL renderer behind [tridi](https://crates.io/crates/tridi): point clouds with eye-dome lighting, meshes, the axis triad and the ground grid, and an egui overlay.

`Surface` opens a winit window and draws the scene on it, a `Frame` at a time. With the `headless` feature, `Offscreen` draws thumbnails with no window and no display.

This is not a general renderer: its API follows what tridi needs and changes with it. To show a cloud or a mesh from your program, use [tridi](https://crates.io/crates/tridi).

Linux only.
