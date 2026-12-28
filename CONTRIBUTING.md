# Contributing

Bugs and ideas go in the issues; the templates ask for what's needed to
reproduce. A pull request is welcome for anything already in
[ROADMAP.md](ROADMAP.md), or after an issue for anything else.

## Build and test

STEP is fastest to build against the system's OpenCASCADE, 7.6 or later:
`opencascade` on Arch and Fedora, `libocct-data-exchange-dev
libocct-ocaf-dev libocct-modeling-algorithms-dev libocct-modeling-data-dev
libocct-foundation-dev` on Debian/Ubuntu. Elsewhere, point
`OCCT_INCLUDE_DIR` and `OCCT_LIB_DIR` at them. Without one, the build
compiles OpenCASCADE from occt-sys (about 10 minutes, once per target dir);
`TRIDI_OCCT=bundled` does that on purpose, as the wheel does.

    cargo build --release
    cargo run --release -p tridi-cli -- FILE
    cargo test

One test renders a thumbnail offscreen: with no GPU it runs on Mesa's
llvmpipe (`libegl-mesa0` and `libgl1-mesa-dri` on Debian/Ubuntu, `mesa` on
Arch), as in CI.

Before pushing, what CI checks on every push and PR:

    cargo fmt --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked
    cargo publish --workspace --dry-run --locked

plus `cargo check --workspace` on the oldest Rust supported, 1.92 (`rust-version` in
`Cargo.toml`).

The lints in `Cargo.toml` deny what can panic or lose data silently:
indexing, `unwrap`, `as` casts, `unsafe` without a `// SAFETY:` comment.
The only way around one is a scoped `#[expect(lint, reason = "...")]`
that says why; tests may unwrap and index.

The files in `tests/data/` are tiny and made for the tests: no real scans
or CAD from anyone's work. The README's screenshots and GIFs come from
synthetic files too (`python3 scripts/samples.py`, recorded with
`scripts/record.sh`).

## Layout

The repository is a Cargo workspace of five crates. Dependencies go one
way, down this list, and nothing depends on `tridi-cli`:

- `crates/tridi-cli/` — the `tridi` command: `main.rs` parses the command
  line and dispatches, `thumb.rs` is `tridi thumb` (pins Mesa's EGL, writes
  the PNG), `desktop.rs` is `tridi theme` with the thumbnail cache. clap,
  eyre, tracing-subscriber and image live here only. The `.deb` metadata is
  in its `Cargo.toml`.
- `crates/tridi/` — the viewer as a library, `show` and `Viewer`; its
  modules, one a concept, are listed here from the top down:
  - `src/viewer/` — the window, what keys and mouse do, its frames.
    - the API, and `KEYS`, the help: `mod.rs`
    - which key does what: `keymap.rs`, one row a key
    - what is a click, which drag pans, the wheel's steps: `gestures.rs`
    - keys and mouse into `Action`s, by what is under the cursor:
      `input.rs`
    - where an `Action` changes the model: `action.rs`, whose `apply`
      hands each one to its concept's `act`
    - a frame and what is read back from it: `frame.rs`
    - the clipboard, screenshots and the note on them: `services.rs`
    - the event loop: `app.rs`; the window: `window.rs`; the loader
      threads: `loader.rs`; the normals' lines: `normals.rs`
  - `src/viewer/ui/` — the panels drawn over the scene, one a file.
    - which show, `draw`, which draws them all, and where a click can
      land: `mod.rs`
    - the legend: `legend.rs`; the keys and the bottom lines: `help.rs`;
      the picks panel: `picks.rs`; the picks' markers and the normals'
      lines: `marks.rs`
    - the color picker, all of it (state, actions, widget, its hold on
      the mouse): `picker.rs`
  - `src/display/` — how the files are drawn, no GL.
    - the settings for all files, joined with a file's own, and the color
      modes a file offers: `mod.rs`
    - each layer's style, whose normals are drawn, what a legend row
      says: `styles.rs`
    - what a user can do to them: `act.rs`
  - `src/pick/` — the points picked, no GL; never imports `viewer/`.
    - the picks, their panel's state and `act`: `mod.rs`
    - the point or the mesh under the cursor: `find.rs`
    - the lines on stdout and the clipboard, the markers, the panel's
      rows: `list.rs`
  - `src/camera/` — the view, no GL.
    - its state and `act`: `mod.rs`
    - the fixed views, framing a box, projection and field of view:
      `views.rs`
    - orbit, pan and zoom: `navigate.rs`; points to screen pixels and
      back: `project.rs`; the view as text: `copied.rs`
  - `src/document.rs` — the files open, each by its id: what it can show
    (so its auto color) and its own settings, a piece made ready for the
    scene, what a loader's end does to it, and turning files off and on.
  - `src/load/` — from a file on disk to a cloud or a mesh.
    - which reader, which way is up, the normals among the fields:
      `mod.rs`
    - what it is read for, and the memory budgets: `purpose.rs`
    - glTF and OBJ through three-d-asset: `asset.rs`; one too big to
      read whole: `streamed.rs`, its bytes `buffers.rs`; the files a
      model names: `folder.rs`
    - meshes made ready, their normals and box: `mesh.rs`; a model's
      parts into few: `merge.rs`; a texture reduced: `texture.rs`
  - `src/color/` — what colors mean.
    - the color modes: `mod.rs`; the two themes: `theme.rs`; the
      desktop's light or dark: `scheme.rs`
  - `src/thumbnail.rs` — what `tridi thumb` draws, behind the `thumbnail`
    feature, for `tridi-cli` only and outside the semver promise.
  - `src/math.rs`, `src/file_id.rs`, `src/count.rs` — the leaves: the
    math and asset types, a file's id, how a count is written.

  The `step` feature (default) brings in `tridi-step`.
- `crates/tridi-render/` — the scene, drawn with OpenGL through three-d.
  It depends on nothing of tridi's, and no other crate names a type of
  three-d or glutin (CI checks it): `layer.rs` a layer's id, data and
  style, `scene.rs` the layers by id, `points.rs` clouds with eye-dome
  lighting and the color ranges (`shaders/`), `mesh.rs`, `guides.rs` the
  triad and grid, `smooth.rs` the smooth shading of a mesh read flat,
  `bounds.rs` a file's box (pure math), `readback.rs` the depth read back
  from a drawn frame, `surface.rs` a window, its GL surface and a frame on
  it, panels included. Behind the `headless` feature, which
  `tridi`'s `thumbnail` turns on: `headless.rs`, the headless EGL context
  on the right GPU, and `offscreen.rs`, `Offscreen`, which owns it and
  draws on it.
- `crates/tridi-step/` — STEP through OpenCASCADE, in a helper process
  embedded in the crate: `helper/occt.cpp` reads, heals and meshes the
  parts, `helper/main.cpp` writes them to the parent, both built by
  `build.rs`; `src/parent.rs` runs the helper with its deadline and reads
  what it sends, `src/helper.rs` holds the embedded executable, `src/lib.rs`
  the API.
- `crates/tridi-formats/` — the point cloud readers. Every byte is
  untrusted, and the crate depends on nothing of tridi's, so the fuzz
  targets build it alone.
  - which reader an extension gets, and what a read keeps: `read.rs`;
    what it gives: `cloud.rs`; its errors: `lib.rs`
  - one file a format: `pcd.rs`, `ply.rs`, `off.rs`, `text.rs`
    (xyz/xyzrgb/pts); what they share: `header.rs`, `scalar.rs`
  - which records a budgeted read keeps: `sample.rs`
  - STL and OBJ as streams, for `tridi`'s meshes: `mesh.rs`; a mesh past
    its budget welded onto a grid: `weld.rs`
- `share/` — the thumbnailer entry, MIME types, `.desktop`, AppStream
  metainfo and app icon that `tridi-cli` embeds. The packages install what
  `tridi generate --install-root` stages from them, with the man pages,
  the completions and the mimetype icon links (`LINKS` in
  `crates/tridi-cli/src/stage.rs`).
- `packaging/` — the PKGBUILD and the `.deb` build (cargo-deb, metadata in
  `crates/tridi-cli/Cargo.toml`) with their install scripts, and the
  licenses of the fonts egui builds into the binary.
- `packaging/repo/` — the package repositories on GitHub Pages:
  `build.sh` makes the APT, pacman and dnf ones from a release's packages,
  signed with the subkey of `tridi.asc` (its primary key is offline);
  `install.sh` is the README's one-line install, served next to them;
  `test.sh` runs it in clean containers, one per distro.
- `python/` — the `tridi` Python package: `show()` in `tridi/__init__.py`
  runs the tridi binary bundled in the wheel (`tridi/_bin/`, filled only by
  the wheel build), writing clouds from memory as binary PCD
  (`tridi/_pcd.py`) to a temp dir. Tests: `pytest python/tests`.
- `packaging/wheel/` — the manylinux wheel: `build.sh` builds the binary
  with `TRIDI_OCCT=bundled` (OpenCASCADE linked into the STEP helper) and
  puts it in `tridi/_bin/`, next to the OpenCASCADE source for the release.
- `tests/data/` — tiny fixtures: PCD and GLB written by Open3D, STEP by
  hand.
- `fuzz/` — cargo-fuzz targets for the readers, and their seeds.
- `docs/` — `history.md` (the decisions, and why) and `media/`, the
  README's screenshots and GIFs.
- `scripts/` — `samples.py` writes the synthetic files behind the
  screenshots, `record.sh` records the GIFs on niri.

Dependencies go one way in `tridi` too: `load/` and `camera/` use
`math.rs`, `color/` uses none of the others, `pick/` uses `camera/`,
`document.rs` uses `load/` and `color/`, `display/` uses `document.rs` and
`color/`, `thumbnail.rs` uses `camera/`, `color/` and `load/`, and
`viewer/` uses them all. None of them imports `viewer/`. Only
`tridi-render` names three-d and glutin, which CI checks; `tridi` takes its
math and asset types from three-d-asset, which draws nothing.

### Where a change goes

- A new key: a row in `viewer/keymap.rs`, its line in `KEYS`
  (`viewer/mod.rs`) and in the README's "Use"; a named key (F5) also in
  `NAMED`; a new action is a variant of its concept's action enum and an
  arm of its `act`. `keymap.rs`'s tests catch a key bound twice, a key
  tridi doesn't read and a help label `KEYS` lacks.
- A new setting a key turns on: said while it's on, for all files in
  `Status` (`viewer/ui/help.rs`), for one file in its legend row (`Look`,
  `display/styles.rs`).
- A new mouse gesture: what makes it in `viewer/gestures.rs`, the `Action`
  it gives in `viewer/input.rs`, its line in `KEYS` and in the README.
- A new thing to do with picked points: a `PickAction` and its arm in
  `pick/mod.rs`'s `act`, its binding in `keymap.rs` or `input.rs`; what it
  leaves to the OS or the GL, a field of `PickEffects`, which `apply`
  hands on as one of `Effects` (both in `viewer/action.rs`) and `App::act`
  (`viewer/app.rs`) does: a field either forgets doesn't compile. What the
  GL must read goes through `Reads` and comes back in `Drawn`
  (`viewer/frame.rs`).
- A new way to color: a `ColorMode` (`color/mod.rs`), its place in C's
  order in `MODES`, which files offer it in `modes` and its `Shade` in
  `shade` (all in `display/mod.rs`), its name in `viewer/ui/legend.rs`,
  the `Shade` itself in `tridi-render` (`layer.rs`, `points.rs`,
  `shaders/`), and the README's `C` row. The compiler catches a miss in
  the code: a `match` without it, or, left out of `MODES`, a variant never
  constructed.
- A new panel: a file in `viewer/ui/`, called from `draw` in its `mod.rs`;
  what it shows, a field of `UiFrame`, filled in `viewer/frame.rs`; turned
  on and off, `Panels` and `PanelAction`; clickable, `Hits` and `input.rs`.
- A new cloud format: its reader in `tridi-formats`, an arm in `read.rs`,
  a fuzz target in `fuzz/`; then the lists of what tridi opens: `EXTS`
  (`tridi-cli/src/desktop.rs`), the `.thumbnailer`, `.desktop` and MIME
  files in `share/`, `FORMATS` in `tridi-cli/src/main.rs`, the READMEs.
  The test `every_type_has_a_definition` catches a type the thumbnailer
  names and `tridi.xml` lacks.
- A new mesh format: an arm in `load/mod.rs`'s `load`, its reader in
  `load/` (in `tridi-formats` if it streams, as STL), bounded by its
  `Purpose`; then the same lists and test as for a cloud.
- Another renderer: `crates/tridi-render/`, behind the API its `lib.rs`
  exports, which `viewer/`, `display/`, `thumbnail.rs`, `document.rs`,
  `camera/navigate.rs`, `file_id.rs` and `lib.rs` (it re-exports
  `RenderError`) use; the GL crates named in CI's boundary step
  (`.github/workflows/ci.yml`) change with it.

Every source file has the same sections in the same order (imports,
constants, errors, the main type, helpers, tests), each fenced by a
`// ==== Title ==== {{{` banner that folds in vim.

## Fuzzing

The point cloud parsers read whatever file Nautilus lists, so they are
fuzzed: `cargo install cargo-fuzz`, then from `fuzz/`,
`mkdir -p corpus/pcd && cargo +nightly fuzz run -O pcd corpus/pcd seeds/pcd`
(or `ply`, `off`, `text`; `stl` and `obj` too, with no seeds). New inputs
go to the first folder, `corpus/` (ignored), so the seeds stay as
committed. A crash lands in
`fuzz/artifacts/`; it becomes a test in `crates/tridi-formats/src/`, next to the reader.

## Commits

One line, [Conventional Commits](https://www.conventionalcommits.org),
no body: `feat(viewer): ...`, `fix(cloud): ...`, `docs(readme): ...`. The
changelog and the release notes are generated from them, so the line is
what a user reads. A decision, with what was turned down and why, goes
in docs/history.md; what's still open in ROADMAP.md; neither in the
commit.

## Releases

1. Set the version in `Cargo.toml`, in `[workspace.package]` and in the
   `version = "..."` of the internal crates in `[workspace.dependencies]`
   (one sed changes both, and `python/pyproject.toml`'s, OLD being the
   current version; it keeps the `=` of `tridi-render`'s), and the
   PKGBUILD's `pkgver`:

       sed -i 's/version = "\(=\{0,1\}\)OLD"/version = "\1X.Y.Z"/' Cargo.toml python/pyproject.toml

   then `cargo check` (for `Cargo.lock`), and add
   `<release version="X.Y.Z" date="YYYY-MM-DD"/>` on top of `<releases>` in
   `share/metainfo/io.github.rccnroll.tridi.metainfo.xml`.
2. Add this release under the changelog's header (`--prepend` would
   repeat the header, and regenerating the whole file would empty 2.0.0,
   where the history starts):

       { sed -n 1,5p CHANGELOG.md; git cliff --unreleased --tag vX.Y.Z --strip header; sed -n '6,$p' CHANGELOG.md; } > CHANGELOG.new
       mv CHANGELOG.new CHANGELOG.md
3. Commit `chore(release): X.Y.Z`, then
   `git tag vX.Y.Z && git push origin main vX.Y.Z`.
4. The Release workflow builds the Arch, Debian and Fedora packages, the
   Python wheel and the AUR `PKGBUILD`, tries the rpm in a clean Fedora
   and the wheel in a clean Debian, and opens a draft release with them
   and this version's changelog. Edit the notes, publish.
5. Publishing starts two workflows that wait for an approval (Actions,
   the run, Review deployments): PyPI sends the wheel, crates.io publishes
   `tridi-formats`, `tridi-render`, `tridi-step`, `tridi` and `tridi-cli`,
   dependencies first. Both use trusted publishing, no tokens. A version
   on crates.io can't be deleted, only yanked. If one fails, run it again
   by hand: `gh workflow run pypi.yml -f tag=vX.Y.Z` (or `crates.yml`). Not
   `crates.yml` once some crates are out: it publishes all five, and a
   version there can't be published twice. The missing ones go one by one,
   in the order above, from the tag's checkout and with a token
   (`cargo login`): `cargo publish -p CRATE --locked`. The Repo workflow,
   which needs no approval, puts the packages in the APT, pacman and dnf
   repositories on GitHub Pages.
6. The AUR package is the release's `PKGBUILD` and `tridi.install`
   assets, rendered from `packaging/arch/PKGBUILD` by
   `packaging/aur/render.sh` for the tag's tarball. Copy those two files
   into the AUR checkout, run `makepkg --printsrcinfo > .SRCINFO` there
   (the AUR refuses a push without it), commit the three and push.
