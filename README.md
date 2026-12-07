# tridi

[![CI](https://github.com/rccnroll/tridi/actions/workflows/ci.yml/badge.svg)](https://github.com/rccnroll/tridi/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

A fast viewer for point clouds, meshes and STEP files on Linux, and the
thumbnails for them in the file manager (Nautilus, Nemo, Caja, Thunar).
One Rust binary does both: a window for looking at the files, and
`tridi thumb`, which the file manager calls to draw their previews without
a window or a GPU.

![Four point cloud tiles in the viewer, one color each, and the legend of the files](docs/media/viewer.png)

![Nautilus showing tridi's thumbnails of pcd, xyzrgb, stl, obj, glb and step files](docs/media/nautilus.png)

- Point clouds: `.pcd` (ascii, binary, binary_compressed; rgb from PCL or
  Open3D), `.ply` without faces, `.xyz`, `.xyzrgb`, `.pts`.
- Meshes: `.glb`/`.gltf` (materials and textures), `.obj`, `.stl`, `.off`,
  `.ply` with faces.
- CAD: `.step`/`.stp` (assemblies and colors), read and tessellated by the
  system's OpenCASCADE, a part per core. Parts show up as they're done,
  and one that's slow gets a coarser second try (the thumbnail is coarse,
  and draws what came in 15 s).

## Features

| | |
|---|---|
| ![Orbiting, panning and zooming four point cloud tiles, then R](docs/media/navigate.gif) | **Navigation**: left drag orbits, right or middle drag (or shift + left) pans, the wheel zooms, `R` resets the view. |
| ![Four tiles turned off and on with the keys 1 to 4](docs/media/files.gif) | **Several files at once**, one color each, so they tell apart; `1`–`9` turn the N-th file off and on, and a legend top left says which is which (`I` hides it); `H` or `?` shows the keys. A file's own colors always win. |
| ![The point size growing and shrinking](docs/media/points.gif) | **Point size** with `+` and `-`; eye-dome lighting gives the cloud its depth. |
| | **Picking**: Shift + click picks a point of a cloud and marks it, Shift + right click takes the last one off. Each prints a line on stdout, `picked #48213 1.234 -0.45 2.1 scan.pcd` or `removed …`: the point's index in the file, its x y z and the file, for an agent or a script to read. The picks also show in a panel bottom right (`P` hides it), where a click on a row or `Ctrl+C` copies the same lines, for when there's no terminal; each row says how far its point is from the one before, a right click takes it off, the row under the cursor lights its marker, and `Delete` takes every pick off. |
| ![The same scene in the light and the dark theme](docs/media/themes.png) | **Two themes** (Nord light and dark) for the window and the thumbnails: `tridi theme dark`. |

## Install (Arch)

From [a release](https://github.com/rccnroll/tridi/releases/latest): download `tridi-*.pkg.tar.zst` and `sudo pacman -U` it.
From the repo (builds the committed HEAD):

    cd packaging/arch && makepkg -si

## Install (Ubuntu 24.04, Debian 12)

From [a release](https://github.com/rccnroll/tridi/releases/latest): download `tridi_*.deb` and `sudo apt install ./tridi_*.deb`.
From the repo (builds the committed HEAD in a Debian 12 container, podman):

    packaging/deb/build.sh

Then, once per user:

    tridi theme dark         # or: tridi theme light (both Nord)

and raise the file manager's size limit (see [File managers](#file-managers)).

`tridi theme` sets the look of the viewer and the thumbnails, and clears
the cached thumbnails of these formats so the file manager redraws them. It has to
run once either way: it writes tridi's thumbnailer entry to
`~/.local/share/thumbnailers/`, where it wins over f3d's (f3d, if
installed, claims glb, stl and obj too), and makes tridi the default app
for these formats (`xdg-mime default`), which a package can't do for its
users. When an upgrade adds a format, the viewer updates both the next
time it opens.

The package itself clears every user's cached thumbnails of these formats
on install and upgrade.

## Install (Fedora)

From [a release](https://github.com/rccnroll/tridi/releases/latest): download `tridi-*.rpm` and `sudo dnf install ./tridi-*.rpm`.
From the repo (builds the committed HEAD in a container, podman):

    packaging/rpm/build.sh

Then `tridi theme dark` once per user, as above.

## Install (Nix, NixOS)

    nix profile install github:rccnroll/tridi

for one user, with no rebuild; or, with this repository as the flake input
`tridi`, `environment.systemPackages = [ tridi.packages.x86_64-linux.default ];`.
Then `tridi theme dark` once per user, as above.

## Install with cargo

    cargo install --locked --git https://github.com/rccnroll/tridi tridi-cli

builds the `tridi` binary into `~/.cargo/bin`. For STEP it uses the
system's OpenCASCADE (`opencascade` on Arch and Fedora, `libocct-*-dev` on
Debian/Ubuntu), or else compiles one in: about 10 minutes, with `cmake`
and a C++ compiler. cargo installs the binary only:
no MIME types, `.desktop` entry, man pages or shell completions. Without
the MIME types the file manager doesn't know `.pcd`, `.xyz` and the
others, and Nautilus's thumbnail sandbox doesn't see `$HOME`, so it can't
run `~/.cargo/bin/tridi`. For thumbnails and the desktop entry, use a
package.

## File managers

Every file manager that reads the freedesktop `.thumbnailer` files shows
tridi's thumbnails; each has its own limit on the size of the files it
thumbnails, which point clouds easily pass:

| File manager | Thumbnails | Raise the size limit to 100 MB |
|---|---|---|
| Nautilus (GNOME) | yes | `gsettings set org.gnome.nautilus.preferences thumbnail-limit 100` (MB; default 50) |
| Nemo (Cinnamon) | yes | `gsettings set org.nemo.preferences thumbnail-limit 104857600` (bytes; default 1 MB) |
| Caja (MATE) | yes | `gsettings set org.mate.caja.preferences thumbnail-limit 104857600` (bytes; default 10 MB) |
| Thunar (Xfce) | yes, through tumbler | no limit by default (`MaxFileSize` under `[DesktopThumbnailer]` in `tumbler.rc`) |
| Dolphin (KDE) | yes, after `tridi theme` | Configure Dolphin, Interface, Previews: "Skip previews for local files above" |
| yazi | yes, after `tridi theme` | no limit |

yazi reads plugins only from the user's config: `tridi theme` writes
tridi's previewer to `~/.config/yazi/plugins/tridi.yazi/` and puts its
rules first in `[plugin] prepend_previewers` of `~/.config/yazi/yazi.toml`,
keeping the rest of the file as it is. A yazi installed after `tridi
theme` is set up the next time tridi opens a window.

Dolphin reads the `.thumbnailer` file from KDE Frameworks 6.6 on; for KDE 5
(Kubuntu 24.04) the `.deb` installs a KIO plugin that does the same. Once
Dolphin's settings have been saved, it previews only with the plugins in
its list: `tridi theme` adds tridi to it in `~/.config/dolphinrc`. Restart
Dolphin afterwards.

With tumbler 4.18 (Debian 12, Ubuntu 24.04) Thunar sometimes misses a
thumbnail the first time a folder opens, and draws it the next; 4.20
doesn't.

## Use

    tridi FILE [FILE ...]              # open files together
    tridi thumb IN OUT SIZE            # what the file manager runs
    tridi theme [light|dark]           # show or switch the theme
    tridi clear-thumbnails [DIR ...]   # drop cached thumbnails of these formats

`--theme light|dark` overrides the saved theme for one run. `tridi --help`
(or `tridi thumb --help`, …) and `man tridi` have the examples, formats
and keys.

In the window: left drag orbits, right or middle drag (or shift + left drag)
pans, the wheel zooms; `R` resets the view, `+`/`-` change the point size (the wheel on a legend row, one file's; a right click puts it back),
`1`–`9` or a click on its legend row turn the N-th file off and on, `A` all of them, `I` hides the legend,
Shift + click picks a point (Shift + right click takes the last one off), `P` shows or hides the picks and `Ctrl+C`
or a click on a pick copies them (a right click takes it off, `Delete` all of them), `H` or `?` shows the keys, `Q` or `Esc` quits.

One file is colored by height (Z); several files get one color each, so
they tell apart. A file's own colors always win, and meshes keep their
materials. glTF opens Y-up, as its standard says; everything else Z-up.
Point clouds get eye-dome lighting, which gives them depth.

The window and the thumbnails always render on the integrated GPU (never
the NVIDIA one: waking it costs seconds), and thumbnails fall back to
llvmpipe inside Nautilus's sandbox, which has no GPU. `TRIDI_DEBUG=1`
prints which device is used.

## From Python

The wheel in [a release](https://github.com/rccnroll/tridi/releases/latest)
(`pip install ./tridi-*.whl`, Linux x86_64) brings the viewer with it, STEP
included: nothing else to install. In place of Open3D's `draw_geometries`:

    import open3d as o3d, tridi
    pcd = o3d.io.read_point_cloud("scan.pcd")
    tridi.show(pcd, "part.step")

numpy arrays and `(points, colors)` work too; see
[python/README.md](python/README.md).

## As a library

The window is a crate too, for any Rust program on Linux, Open3D's
`draw_geometries` style. In `Cargo.toml`:

    tridi = { git = "https://github.com/rccnroll/tridi" }

then:

    tridi::show(["scan.pcd", "part.step"])?;

Clouds a program computed go in through `tridi::Viewer`; how, and how to
build without STEP and OpenCASCADE, is in
[crates/tridi/README.md](crates/tridi/README.md).
The point cloud readers alone, with no window, are
[tridi-formats](crates/tridi-formats).

## Develop

    cargo test                   # one test renders on llvmpipe (Mesa, no GPU)
    cargo run --release -p tridi-cli -- FILE

How the code is laid out, what CI checks, fuzzing, the commit style and how
a release is cut are in
[CONTRIBUTING.md](CONTRIBUTING.md); what changed in each release in
[CHANGELOG.md](CHANGELOG.md). Security issues go through
[SECURITY.md](SECURITY.md), not the issues.

## History

1.0 was Python + Open3D launched by `uv`, with an f3d-drawn thumbnailer,
kept in dotfiles; this repository starts at 2.0, the Rust rewrite, which
dropped STEP until 2.2 brought it back (through OpenCASCADE since 2.8);
3.0 split it into crates, so the viewer works from other programs, and
3.1 brought it to Fedora, NixOS, Dolphin and yazi. Up to
2.2.0 it was called pcdview (same tags, same history).
Why and how is in [docs/history.md](docs/history.md).

## License

MIT or Apache-2.0, at your option: [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE).
