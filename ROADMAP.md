# Roadmap

What's still open, from urgent to low. Work goes top down; a done item
leaves this file (the CHANGELOG lists it), and the decisions it took go
in [docs/history.md](docs/history.md), under the release that shipped it.

## Medium

- [ ] Live updates from code (27/11): `v = tridi.Viewer()`, `v.update(name,
  points, colors)` without blocking, then `v.transform(name, 4x4)` to move
  a cloud or a STEP part without sending it again (an ICP, a bead moving
  over a CAD), maybe a timeline as rerun has. One protocol on the tridi
  process's stdin for Python and Rust; `show()` keeps its signature.
  The refactor (13/12) left the seam: a stdin reader sends
  `UserEvent::Command(Action)`, files live in a `Document` keyed by a
  stable `FileId`, the scene's layers are keyed by it, and loading
  (`Document::piece`/`finish`) is tested without a window. To add with
  their callers: replace, remove and move (a model matrix per layer),
  with picks, normals, point colouring and bounds following the
  transform in the same change; N's line cache keyed by file, not
  legend position; a removed file's picks keeping their path.

- [ ] wgpu instead of OpenGL (12/12), as a one-day spike first: a thumbnail
  in at most 150 ms, the discrete GPU never woken on a hybrid laptop
  (`VK_LOADER_DRIVERS_DISABLE=nvidia*`, or wgpu's GL backend for the
  thumbnails, which also runs on llvmpipe in Nautilus's sandbox), 10 M
  points at 60 fps or more on the integrated GPU. If it passes,
  `tridi-render` is rewritten behind the same scene API; `RenderError` and
  `Theme` change with it, so that release is 4.0. It opens the way to macOS
  (7 below).

## To discuss

Ideas taken from CloudCompare, Open3D and rerun (09/12), not decided yet.
Fixed views, the orthographic camera, axes, the grid, orbiting around a
point, colouring by a field and EDL shipped with the new keymap (3.3).
With live updates: 4, 5.

1. [ ] Fuller measuring on picks: the angle between three picks, ΔX/ΔY/ΔZ,
   a label next to the point in the scene. Small. (CloudCompare's point
   list picking, Open3D's `add_3d_label`)
2. [ ] C already colours points by a field of the file (intensity,
   curvature, any PCD/PLY field) on a blue-to-amber ramp. Missing: a bar
   that shows which value each colour means, and a range to set by hand,
   so one outlier (a reflection) doesn't squash the rest into the low
   colours; a scale bar in the orthographic view. Small-medium.
   (CloudCompare's scalar fields)
3. [ ] A clipping box or plane, to see a bead's cross section on the part.
   Medium; small-medium if axis-aligned and moved with keys.
   (CloudCompare's cross section)
4. [ ] Shapes from code: arrows, boxes, polylines, axes (torch path, TCP,
   region of interest). API, with live updates. Medium. (rerun's
   `Arrows3D`, `Boxes3D`, `LineStrips3D`, `TransformAxes3D`)
5. [ ] Time for live updates: a `time=` in `update()` and a slider.
   (rerun's timeline, Open3D's `current_time`)
6. [ ] STEP assemblies as a tree in the legend, each part on and off.
   Medium. (rerun's entity tree)
7. [ ] macOS, in two parts. The viewer and the libraries: OpenCASCADE
   built for arm64 and x86_64, a macOS runner in the release, a Homebrew
   tap (`brew install rccnroll/tridi/tridi`) as install.sh's branch for
   macOS. Thumbnails in Finder: a Quick Look extension inside a signed,
   notarized app (Apple Developer account, 99 $/year), reusing the
   thumbnail renderer. Rendering: OpenGL is deprecated on macOS and stuck
   at 4.1. Either it is enough as it is (three-d needs no more), or a layer
   that hides the GPU API: wgpu (one code on Vulkan, Metal, DirectX 12,
   rerun's choice; it means leaving three-d), or ANGLE / MoltenVK to run
   the OpenGL or Vulkan code on Metal. Medium for the viewer, large for
   thumbnails.

Left out as processing, not viewing: editing and segmentation,
registration (ICP), surface reconstruction, cloud-to-CAD distances (2
can show one computed elsewhere), filters and downsampling.

## Low

- [ ] Open3D's scan GLBs are Z-up, and tridi follows glTF's Y-up: their
  thumbnails and views come out on their side next to the .pcd. Maybe recognize Open3D's GLBs (its generator string) and
  treat them as Z-up.

- [ ] Which other CAD formats are worth it: IGES first. OpenCASCADE
  reads it (`IGESCAFControl_Reader`, colors too), the rest of the STEP
  path would serve as is.

- [ ] A tldr page. tldr-pages takes projects maintained for at
  least a year, or notable ones: not before 2027-09-25. ~5 examples, from the help.
- [ ] More ways to install: AUR (`tridi`, or `tridi-bin` from the
  release; each release attaches a `PKGBUILD` rendered from the arch one,
  ready to push, but the AUR closed new accounts on 2026-10-08: push it
  when they reopen),
  nixpkgs. Not a Flatpak: it can't give the file manager its thumbnails
  (docs/history.md, 3.2.0).
