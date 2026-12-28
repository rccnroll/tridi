# History

The decisions behind tridi, release by release, newest first: what was
chosen, what was turned down, and why, so they don't get argued again. What
changed is in [CHANGELOG.md](../CHANGELOG.md); what's still open in
[ROADMAP.md](../ROADMAP.md). Up to 2.2.0 the project was called pcdview.

## 3.4.0

- **The code by concept, and the renderer in its own crate, tridi-render.**
  Camera, picking, color, display rules, keys, loading, the document and
  the panels each live in one module, so a feature lands in one place;
  tridi-render holds every three-d, glutin and GL type, and CI checks no
  other crate links them, so the wgpu rewrite replaces that crate's
  insides. `tridi` asks for its exact version: its API changes with
  `tridi`'s in minor releases, and a published manifest can't be edited.
  Turned down: rendering as a module until wgpu (the compiler wouldn't
  hold the boundary meanwhile), and generating the help text from the key
  table (`KEYS` stays written by hand, a test checks it).
- **Every setting off its start is written somewhere.** The bottom lines
  say all files' (W S B N too), a legend row what its file does unlike the
  others; with the legend closed, as with one file, they also say the color
  mode and how many files are off. A switch that changes no open file (W on
  a cloud) isn't said. Turned down: a note at each press, gone when you
  look back.

## 3.3.0

- **The theme follows the desktop, and thumbnails are transparent in mid
  tones that read on a light and a dark manager.** The viewer is `auto`
  unless `tridi theme light|dark` pins it. Nautilus's sandbox sees neither
  the portal nor `~/.config/tridi`, so a thumbnail can't know the theme.
  Turned down: rewriting the entry and clearing the cache when the theme
  changed at the next viewer start (thumbnails lag behind); the same with a
  watcher service always running (to install and uninstall). The first run
  moves a saved light or dark to auto, once, saying so, and clears the old
  opaque thumbnails. yazi's old previews are skipped, not deleted: the
  plugin's cache key changed (deleting meant emptying a directory the user
  may have pointed anywhere).
- **The number keys are views (1 3 7 9), no longer file toggles.** 1-9
  stopped at the 9th file, so with 12 files open the feature looked broken;
  the legend's rows toggle any number of files.
- **No key needs a numeric keypad,** which many laptops lack: the views are
  on the number row. `[` and `]` (AltGr on Italian keyboards) are only
  aliases of Shift + wheel.
- **H J K L step the orbit (vim's directions), so help moved to ? and F1.**
- **Colors are computed in the point shader (picked over recoloring on the
  CPU).** Positions, own colors, normals and the active field are uploaded
  once and each layer's mode, tint and ramp are uniforms, so a change to
  one file is instant and costs no memory. Recoloring on the CPU was less
  new code, but slow on big scans and a second copy of every cloud.
- **"Under the mouse" is the one rule for where a key acts:** on a legend
  row, that file; anywhere else, all files, keeping each file's own
  settings. Ctrl+C follows it too: the picks over their panel, else the
  view.
- **Tints past the palette's six are generated, never repeated:** golden
  angle hues at the palette's saturation and lightness, kept away from the
  background. From the 7th file on they used to repeat, and two red clouds
  couldn't be told apart.
- **Normals are short lines, one per screen cell, depth tested and
  foreshortened, the ones facing away in orange,** so a wrong one stands
  out without covering the cloud as Open3D's black lines do. tridi doesn't
  estimate normals a file lacks: that is processing, not viewing.
- **F12 saves the scene without the panels,** at window size, next to
  where tridi was started (the pictures folder when that is `/`, as from a
  launcher), and prints the path like a pick.
- **A file tridi didn't write is untrusted, the thumbnail above all:** the
  file manager runs it on every download. A glTF or OBJ reads only regular
  files beneath its own folder, through no link (`openat2` with
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`, a per-component walk where that
  is missing); a pipe or device is refused before it is read; root's
  post-install clears caches through held folders. Turned down: refusing
  external files in thumbnails (every `.gltf` with a `.bin` would lose its
  thumbnail), and patching `/dev/zero` alone.
- **A thumbnail's memory doesn't grow with the file.** Clouds are read as an
  even sample while streaming (about 1M points per 256 px: 500k already
  looked identical); meshes past a triangle budget are welded onto a grid
  (sampling triangles left holes where the background showed through);
  textures are reduced to what is drawn. `tridi thumb` runs under a 1.5 GiB
  `RLIMIT_DATA`, set by llvmpipe's threads in Nautilus's sandbox, not by
  the models; STEP gets 60 s and its own 2 GiB, because OpenCASCADE parses
  the whole file. Measured: 50M points from 3.5 GB to 233 MB.
- **Every file gets a thumbnail:** a big model is streamed, never refused
  for its size (a first version did, and lost the thumbnails of big OBJs).
- **The window shows an even sample past a 600 MB byte budget,** and says
  "showing X of Y". A byte budget, not a point count: a cloud with 64 fields
  per point would otherwise hold gigabytes. A pick on a sample prints `#-`:
  mapping back to the file's record would cost 4-8 bytes per point for as
  long as the window is open.
- **Colors are bytes in memory and on the GPU** (12 bytes per point down to
  3), an API break in `tridi-formats` taken in a minor release: a new major
  waits for a change as big as the wgpu renderer. `Cloud` and
  `ReadOptions` are `#[non_exhaustive]`, so later fields break nobody.
- **STL is drawn flat:** it stores one normal per facet, and CAD parts have
  hard edges. S smooths across faces that meet under 30°, so a box stays a
  box.
- **The viewer is one document of files with stable ids, and every key,
  click and command is an `Action` with one `apply`** (#20), the seam live
  updates will feed. The packages install one staged tree from
  `tridi generate --install-root` and run one `tridi post-install` (#21),
  instead of five hand-kept file lists and four scripts.

## 3.2.0 (2026-12-07)

- **One `curl | sh` installer, in front of signed package repositories.**
  Colleagues downloaded every release by hand. Not a binary in
  `~/.local/bin` (OpenCode's way) and not a Flatpak: Nautilus's thumbnail
  sandbox doesn't see `$HOME`, and a Flatpak can't put a `.thumbnailer` on
  the host. tridi has to be a system package, so the script adds the
  repository and lets apt, dnf or pacman install and update it.
- **The repositories are static files on GitHub Pages,** rebuilt from each
  published release: no server to run. Signed with an Ed25519 key whose
  primary part only certifies and stays offline; a leaked signing subkey is
  revoked and replaced without users importing a new key.
- **On Arch, tridi alone, never `-Syu`.** Upgrading the whole system to
  install one package was too much; refreshing Arch's databases without
  upgrading would be a partial upgrade. Only `[tridi]`'s database is
  refreshed.
- **OpenCASCADE linked into the `.deb`,** as in the rpm and the wheel.
  Depending on the system's tied the `.deb` to one OpenCASCADE version
  (7.6 on Debian 12 and Ubuntu 24.04, 7.8 on Debian 13 and Ubuntu 26.04).
- **The packages add the repository themselves,** so an install by hand
  from a release updates too. The `.deb`'s key and source are conffiles in
  `/etc/apt/`, so `apt remove` keeps them together.
- **PyPI and crates.io from the release, behind an approval,** through
  trusted publishing: no tokens stored.

## 3.1.0 (2026-12-07)

- **tridi has to run on every colleague's machine:** Arch, Ubuntu 24.04,
  Debian, Fedora and NixOS; Nautilus, Dolphin and yazi.
- **`tridi theme` installs the yazi plugin.** yazi reads plugins only from
  the user's config, which a package can't write. It edits `yazi.toml` in
  place (toml_edit) so the user's comments and order stay.
- **A KIO plugin for Dolphin on KDE 5.** KDE Frameworks 6.6 and later read
  the freedesktop `.thumbnailer` files; Kubuntu 24.04 (Frameworks 5.115)
  doesn't. `tridi theme` also enables it in `dolphinrc`, because Dolphin
  keeps a plugin installed after the user saved its settings turned off.
- **The `.deb` lists its dependencies by hand.** cargo-deb's `$auto` scans
  every library in the package and, through the KIO plugin, would pull KDE
  onto every GNOME install.
- **One `.rpm` built in manylinux_2_28 with OpenCASCADE linked in,** so it
  fits every Fedora release whatever OpenCASCADE it ships.
- **A Nix flake, no NixOS module.** There is no service or option to
  configure, and the per-user setup is still `tridi theme`.

## 3.0.0 (2026-12-07)

- **The Python viewer is always a separate process.** No OpenGL in Python, a
  crash never takes Python down, and the same shape allows live updates
  later (a cloud replaced, a transform applied), as rerun does. The wheel
  carries the binary with OpenCASCADE linked in, so nothing else is
  installed.
- **A workspace of four crates,** because other Rust programs needed a
  library. `tridi-formats` depends only on thiserror, so a program that only
  reads files doesn't pull in the GL and window stack, and the fuzz targets
  build it alone. `tridi` builds without STEP (`default-features = false`),
  which is how docs.rs builds it.
- **Without a system OpenCASCADE, `tridi-step` builds one from occt-sys and
  links it statically,** so `cargo add tridi` needs nothing installed. The
  cost is about 10 minutes on the first build. Static is fine under
  LGPL-2.1 because the helper's source is open and anyone can relink it.
- **Thumbnails stay out of the API.** They need a headless EGL context on
  the right GPU and Mesa pinned, which only the binary should promise. They
  sit behind a `thumbnail` feature outside the semver promise.
- **STEP runs in a C++ helper embedded in the crate, run from memory
  (memfd).** The child used to be the binary itself (`current_exe`), which
  in a host program is the host. An `init()` call at the top of the host's
  `main` was turned down: one more thing to remember, and forgetting it
  fails only when a STEP file opens.
- **Where memfd can't run, the helper goes to `~/.cache/tridi/`, else to
  `tridi-<uid>` in the temp dir, refused unless it is ours and mode 0700.**
  In a directory every user writes to, another user could plant a helper.
- **The event loop is kept per thread, so `show()` works again after its
  window closes.** winit allows one event loop per process, so a window
  from another thread is an error.

## 2.8.0 (2026-10-09)

- **OpenCASCADE replaces monstertruck for STEP.** On an 84 MB Creo assembly
  monstertruck left fins: it sometimes gets a boundary point's surface
  parameters wrong or meshes outside a face's trim. Mesh filters left holes
  and one fin. OpenCASCADE, the kernel behind FreeCAD and f3d, meshes the
  same file clean. XCAF then reads assembly structure and colors.
- **Shape healing runs per part, one part per core,** not in the reader:
  it took 27 of the 33 s of reading on one core. Before OCCT 7.8 there is
  no per-part healing API, so the reader heals on one core there.
- **The STEP child sends each solid as soon as it is done.** It used to
  send everything at the end, so one stuck solid made the deadline throw
  away all the others and the file opened empty. Thumbnails keep a 15 s
  budget and draw whatever arrived.
- **The child is killed after 60 s with no new solid.** The Creo file has a
  34 s gap between two real solids, so a shorter timeout can't tell slow
  from stuck.

## 2.7.0 (2026-10-08)

- **Files load in parallel and the window opens with the first one.** A STEP
  file that hangs (one in twelve of the real parts tried) used to keep the
  window empty for 15 s.
- **Keys 1-9 follow the command line order,** so a failed file doesn't
  shift the others.

## 2.6.0 (2026-10-08)

- **The package ships Papirus-sized symlinks to the mimetype icon.** GTK
  looks up a file icon's generic name in the current theme before hicolor,
  so under Papirus a `.pcd` got Papirus's generic icon. The app icon has one
  name and falls through to hicolor, so it needs no copies.
- **App id `io.github.rccnroll.tridi` with AppStream metainfo,** which
  Flatpak and software centers need.
- **`SECURITY.md` with private reporting,** since the thumbnailer parses
  untrusted files.
- **The repository went public with history from 2.0.0 on.** Before that it
  was Python, prototypes and chezmoi. Rulesets protect `main` and `v*` tags,
  outside workflows wait for approval, and contributions come as pull
  requests with no outside write access.

## 2.5.0 and 2.5.1 (2026-10-07)

- **Help is drawn in the window (H or ?; ? and F1 since 3.3).** Printed to
  the terminal it was useless when launched from Nautilus.
- **I toggles the legend,** leaving L free for lighting, as in Open3D.
- **The panels use egui through three-d's `egui-gui`,** accepting a binary
  from 7.2 to 11 MB and MSRV 1.92.

## 2.4.0 and 2.4.1 (2026-10-07)

- **A test pins the `Exec` lines of the thumbnailer entries,** which must
  keep parsing.
- **Man pages and completions come from a hidden `tridi generate DIR`,** not
  a `build.rs`, which would pull clap into the build dependencies. File
  arguments complete any path: clap's static completions can't filter by
  extension.
- **`cloud::parse` is fuzzed,** because Nautilus runs `tridi thumb` on any
  matching file. Within seconds it found a panic and headers that
  preallocated exabytes, so allocation is capped by the file size. Meshes go
  through three-d-asset and STEP through its watchdog, so they aren't fuzzed.
- **`rustfmt.toml` at 140 columns,** since no narrower width matched the
  existing code. License MIT OR Apache-2.0.

## 2.3.0 and 2.3.1 (2026-10-06)

- **Renamed to tridi:** the name was free on the AUR, in the Arch repos and
  on crates.io. The package `replaces` pcdview.
- **The `.deb` is built in a Debian 12 container,** so the binary needs
  glibc 2.36 at most.
- **winit 0.30 and glutin 0.32 instead of three-d's pinned winit 0.28.**
  GNOME at scale 2 rejected the old title bar.

## 2.2.0 (2026-09-28)

- **STEP in Rust, with monstertruck over truck.** On twelve test files both
  opened 11; monstertruck gave cleaner meshes and was actively maintained,
  truck twisted one part and missed faces on another. The risk was one
  person's fork. (Replaced by OpenCASCADE in 2.8.)
- **STEP meshing runs in a child process, not a thread,** because a hanging
  file grows memory ~20 MB/s. The child is killed at the deadline.
- **The key light comes from above-left of the camera,** not from the eye:
  light CAD colors looked flat on the light theme. The file's colors are
  kept as they are.
- **Rewriting the user's thumbnailer copy also clears cached thumbnails.**
  Thumbnails drawn by a stale entry with the wrong theme stayed cached.

## 2.1.0 (2026-09-28)

- **`tridi theme` runs `xdg-mime default`** so STL, OBJ, PLY and OFF stop
  opening in f3d. A package can't set a user's default apps.
- **The viewer rewrites the user's thumbnailer copy when it differs from
  the package's,** so a changed MIME list doesn't go stale.
- **`*.pcd` is claimed over Photo CD,** since Zivid headers don't start
  with `# .PCD`.

## 2.0.0 (2026-09-25)

- **A rewrite in Rust, viewer and thumbnailer in one binary.** 1.0 was
  Python and Open3D: over 1.1 s for `import open3d` and 1.3 GB of
  dependencies. STEP was left out: Rust had no mature tessellator short of
  compiling OpenCASCADE.
- **three-d for rendering.** The prototype drew the first frame in ~120 ms
  and a 256 px thumbnail in ~80 ms, as a 2.6 MB binary. The risk is one
  maintainer and slow releases. 0.19 dropped `HeadlessContext`, so the
  thumbnail context is built by hand with glutin on an EGL device, which
  also lets tridi pick the GPU.
- **Thumbnails replace f3d's:** f3d took 1.1-4.5 s, tridi 226 ms for 61k
  points in Nautilus's sandbox.
- **Rendering always on the iGPU, never NVIDIA,** with llvmpipe as fallback,
  so thumbnails don't wake the dGPU from D3cold. In the cleared sandbox
  environment `__EGL_VENDOR_LIBRARY_FILENAMES` is pinned to Mesa so glvnd
  doesn't load NVIDIA's EGL (226 ms instead of 367 ms). Mesa's
  `pci id for fd` noise can't be silenced by an env var, so stderr is closed
  while EGL starts.
- **The theme goes through a user copy of the `.thumbnailer`** in
  `~/.local/share/thumbnailers/`, with `--theme` on its `Exec=` line. The
  sandbox sees neither `$HOME` nor the session bus and clears the
  environment. The copy is written for the light theme too: f3d's entries
  also claim glb, stl and obj, and the user directory takes precedence.
- **tridi caps no file size;** Nautilus's `thumbnail-limit` stops bigger
  files.
- **Normals are computed only when the file has none.** 1.0 always
  recomputed them because assimp read GLB normals wrong.
- **glTF opens Y-up, as its spec says; everything else Z-up.**
- **Thumbnails draw points 2 px wide:** at 1 px sparse scans showed their
  gaps as stripes.
- **The PKGBUILD lives in `packaging/arch/`,** not at the root, where
  makepkg's `src/` would collide with Rust's.
