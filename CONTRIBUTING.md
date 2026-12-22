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
- `crates/tridi/` — the viewer as a library: `show` and `Viewer`. The
  window in `src/viewer/`: `mod.rs` the API; `keymap.rs` the key table,
  one row a key; `gestures.rs` the clicks, which drag pans and the
  wheel's steps; `input.rs` keys and mouse into `Action`s, by what is
  under the cursor; `action.rs` `apply`, the one place the model
  changes, which hands each action to its concept's `act`; `frame.rs` a
  frame and what it reads back; `services.rs` the clipboard and
  screenshots; `app.rs` the event loop; `loader.rs` the loader threads;
  `window.rs` opens the window; `normals.rs` the normals lines. Its
  panels, one a file, in `src/viewer/ui/`: `mod.rs` which show, `draw`,
  which draws them all, and where a click can land; `legend.rs` the
  legend; `help.rs` the keys and the lines at the bottom; `picks.rs` the
  picks panel; `marks.rs` the picks' markers and the normals lines
  drawn; `picker.rs` the color picker, all of it: state, actions, widget
  and its hold on the mouse. The view, no GL, in `src/camera/`: `mod.rs`
  its state and `act`, the one place an action changes it; `views.rs`
  the views and how a box is framed, the projection and field of view;
  `navigate.rs` orbit, pan and zoom; `project.rs` points to screen
  pixels and back; `copied.rs` the view as text. Picking, no GL either,
  in `src/pick/`, which never imports `viewer/`: `mod.rs` the picks,
  their panel's state and `act`, the one place an action changes them;
  `find.rs` the point or the mesh under the cursor; `list.rs` the lines
  on stdout and the clipboard, the markers and the panel's rows. From a
  file on disk to what is shown, in `src/load/`: `mod.rs` what a file is
  (a cloud or a mesh, which way is up) and its normals among its fields;
  `purpose.rs` what it is read for and the budgets; `asset.rs` glTF and
  OBJ through three-d-asset; `streamed.rs` one too big to read whole,
  `buffers.rs` its bytes; `mesh.rs` the meshes made ready and their
  geometry; `merge.rs` a model's parts into few; `texture.rs` a texture
  reduced; `folder.rs` the files a model names. The files open, in
  `document.rs`: each by its id, what it can show (so its auto mode) and
  its own settings, a piece made ready for the scene, what one read or a
  file all in does to them, and `act`, which turns them off and on. How
  they are drawn, no GL, in `src/display/`: `mod.rs` the settings for
  all files and the rules that join them with a file's own; `styles.rs`
  each layer's style, the files whose normals are drawn and what a
  legend row says; `act.rs` what a user can do to them. A file's id is
  in `file_id.rs`; the math and asset types in `math.rs`; what a file's
  colors mean, in `src/color/`: `mod.rs` the modes, `theme.rs` the two
  themes, `scheme.rs` the desktop's light or dark. Behind the
  `thumbnail` feature, for `tridi-cli` only and outside the semver
  promise: `thumbnail.rs`. The `step` feature (default) brings in
  `tridi-step`.
- `crates/tridi-render/` — the scene, drawn with OpenGL through three-d.
  It depends on nothing of tridi's, and no other crate names a type of
  three-d or glutin (CI checks it): `layer.rs` a layer's id, data and
  style, `scene.rs` the layers by id, `points.rs` clouds with eye-dome
  lighting and the color ranges (`shaders/`), `mesh.rs`, `guides.rs` the
  triad and grid, `bounds.rs` a file's box (pure math), `readback.rs` the
  depth read back from a drawn frame, `surface.rs` a window, its GL surface
  and a frame on it, panels included. Behind the `headless` feature, which
  `tridi`'s `thumbnail` turns on: `headless.rs`, the headless EGL context
  on the right GPU, and `offscreen.rs`, `Offscreen`, which owns it and
  draws on it.
- `crates/tridi-step/` — STEP through OpenCASCADE, in a helper process
  embedded in the crate: `helper/occt.cpp` reads, heals and meshes the
  parts, `helper/main.cpp` writes them to the parent, both built by
  `build.rs`; `src/parent.rs` runs the helper with its deadline and reads
  what it sends, `src/helper.rs` holds the embedded executable, `src/lib.rs`
  the API.
- `crates/tridi-formats/` — the point cloud readers, one file per format
  (pcd, ply, off, xyz/xyzrgb/pts). Every byte is untrusted, and the crate
  depends on nothing of tridi's, so the fuzz targets build it alone.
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

Every source file has the same sections in the same order (imports,
constants, errors, the main type, helpers, tests), each fenced by a
`// ==== Title ==== {{{` banner that folds in vim.

## Fuzzing

The point cloud parsers read whatever file Nautilus lists, so they are
fuzzed: `cargo install cargo-fuzz`, then from `fuzz/`,
`mkdir -p corpus/pcd && cargo +nightly fuzz run -O pcd corpus/pcd seeds/pcd`
(or `ply`, `off`, `text`). New inputs go to the first folder, `corpus/`
(ignored), so the seeds stay as committed. A crash lands in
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
