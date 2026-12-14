<p align="center">
  <img src="share/icons/hicolor/scalable/apps/io.github.rccnroll.tridi.svg" width="112" alt="tridi's icon">
</p>

<h1 align="center">tridi</h1>

<p align="center">
  <b>Point clouds, meshes and STEP files on Linux: a fast viewer, and their thumbnails in every file manager.</b>
</p>

<p align="center">
  <a href="https://github.com/rccnroll/tridi/actions/workflows/ci.yml"><img src="https://github.com/rccnroll/tridi/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/rccnroll/tridi/releases/latest"><img src="https://img.shields.io/github/v/release/rccnroll/tridi" alt="Latest release"></a>
  <a href="https://pypi.org/project/tridi/"><img src="https://img.shields.io/pypi/v/tridi" alt="PyPI"></a>
  <a href="https://crates.io/crates/tridi"><img src="https://img.shields.io/crates/v/tridi" alt="crates.io"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20x86__64-informational" alt="Linux x86_64">
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License: MIT OR Apache-2.0"></a>
</p>

<p align="center">
  <a href="#tour">Tour</a> ·
  <a href="#thumbnails-in-the-file-manager">Thumbnails</a> ·
  <a href="#install">Install</a> ·
  <a href="#use">Use</a> ·
  <a href="#from-python">Python</a> ·
  <a href="#from-rust">Rust</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/hero-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/media/hero-light.png">
  <img src="docs/media/hero-dark.png" width="100%" alt="A terrain scan in four point cloud tiles, one color each, with the legend of the files">
</picture>

One Rust binary does two jobs: a window for looking at the files, and
`tridi thumb`, which the file manager calls to draw their previews without
a window or a GPU. The same window opens from Python and Rust, in place of
Open3D's `draw_geometries`.

## Quickstart

```sh
curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh
tridi theme auto                     # once: thumbnails on, in Nautilus, Dolphin and yazi
tridi scan.pcd part.step             # open files together
```

## Tour

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/media/files.gif" alt="Four tiles, one color each: A turns them all off and on, C colors them by X, Y and Z and back"><br>
      <b>Many files at once.</b> One color each and a legend; a click on a row turns a file off and on, C colors them by X, Y, Z or a field.
    </td>
    <td width="50%" valign="top">
      <img src="docs/media/legend.gif" alt="The wheel on a legend row changes one tile's point size, clicks on the rows turn tiles off and on"><br>
      <b>Tune each cloud from the legend.</b> The wheel on a row sizes that file's points, a click hides it.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/media/picks.gif" alt="Shift + click picks three points, the panel bottom right lists them with the distances"><br>
      <b>Pick points.</b> Shift + click; the panel gives the distances, and each pick is a line on stdout for a script to read.
    </td>
    <td width="50%" valign="top">
      <img src="docs/media/step.png" alt="A STEP part, a link rod, in the viewer"><br>
      <b>STEP files.</b> Assemblies and colors through OpenCASCADE, a part per core, shown as they're done.
    </td>
  </tr>
</table>

Point clouds: `.pcd` (ascii, binary, binary_compressed; rgb from PCL or
Open3D), `.ply`, `.xyz`, `.xyzrgb`, `.pts`. Meshes: `.glb`/`.gltf`
(materials and textures), `.obj`, `.stl`, `.off`, `.ply` with faces. CAD:
`.step`/`.stp`. Two Nord themes, light and dark, for the window: it
follows the desktop's, or `tridi theme light|dark` picks one. Thumbnails are
transparent, so they suit any theme.

## Thumbnails in the file manager

<p align="center">
  <img src="docs/media/nautilus.png" width="49%" alt="Nautilus showing tridi's thumbnails of pcd, xyzrgb, stl, obj, glb and step files">
  <img src="docs/media/dolphin.png" width="49%" alt="Dolphin showing tridi's thumbnails of the same files">
  <img src="docs/media/yazi.png" width="70%" alt="yazi in a terminal, previewing a STEP file with tridi">
</p>
<p align="center"><sub>Nautilus (GNOME) · Dolphin (KDE) · yazi, in the terminal</sub></p>

Every file manager that reads the freedesktop `.thumbnailer` files shows
tridi's thumbnails. Each has its own limit on the size of the files it
thumbnails, which point clouds easily pass:

| File manager | Thumbnails | Raise the size limit to 100 MB |
|---|---|---|
| Nautilus (GNOME) | yes | `gsettings set org.gnome.nautilus.preferences thumbnail-limit 100` (MB; default 50) |
| Dolphin (KDE) | yes, after `tridi theme` | Configure Dolphin, Interface, Previews: "Skip previews for local files above" |
| yazi | yes, after `tridi theme` | no limit |
| Nemo (Cinnamon) | yes | `gsettings set org.nemo.preferences thumbnail-limit 104857600` (bytes; default 1 MB) |
| Caja (MATE) | yes | `gsettings set org.mate.caja.preferences thumbnail-limit 104857600` (bytes; default 10 MB) |
| Thunar (Xfce) | yes, through tumbler | no limit by default (`MaxFileSize` under `[DesktopThumbnailer]` in `tumbler.rc`) |

<details>
<summary>yazi, Dolphin and Thunar in detail</summary>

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
</details>

The thumbnails render on the integrated GPU when there is one, and on
llvmpipe inside Nautilus's sandbox, which has no GPU.

Nautilus draws a checkerboard behind every transparent thumbnail, on
purpose: it keeps white images visible on a light theme. To show the
window's own background instead, as Dolphin and yazi do, add this line to
`~/.config/gtk-4.0/gtk.css` and reopen Nautilus:

```css
.nautilus-image.file-thumbnail { background: none; }
```

It applies to every thumbnail, transparent pictures included, and relies on
a class name inside Nautilus (tried on 51) that a later version may rename.

## Install

```sh
curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh
```

On Debian, Ubuntu, Fedora, Arch and their derivatives it adds tridi's
signed package repository and installs tridi from it, so tridi updates
with the rest of the system (`apt upgrade`, `dnf upgrade`, `pacman -Syu`,
or the desktop's updater). On NixOS it installs the flake. It asks for
your password through sudo; [the script](packaging/repo/install.sh) does
what's below. Running it again updates tridi. Its options go after
`sh -s --`: `--theme auto|light|dark` sets the theme too, `--uninstall`
removes tridi and its repository, `--help` lists the rest.

<details>
<summary>Without the script</summary>

Debian 12 and 13, Ubuntu 24.04 and later:

```sh
sudo curl --create-dirs -fsSLo /etc/apt/keyrings/tridi.asc https://rccnroll.github.io/tridi/tridi.asc
printf 'Types: deb\nURIs: https://rccnroll.github.io/tridi/apt/\nSuites: ./\nSigned-By: /etc/apt/keyrings/tridi.asc\n' | sudo tee /etc/apt/sources.list.d/tridi.sources
sudo apt update && sudo apt install tridi
```

Fedora:

```sh
sudo curl -fsSLo /etc/yum.repos.d/tridi.repo https://rccnroll.github.io/tridi/rpm/tridi.repo
sudo dnf install tridi
```

Arch:

```sh
curl -fsSL https://rccnroll.github.io/tridi/tridi.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 8678DB8B6DDD99C803179BCFF978939D2E186155
printf '\n[tridi]\nServer = https://rccnroll.github.io/tridi/arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu tridi
```

The packages are signed with the key
`8678 DB8B 6DDD 99C8 0317 9BCF F978 939D 2E18 6155`. The `.deb` and the
`.rpm` in [the latest release](https://github.com/rccnroll/tridi/releases/latest)
add the repository themselves: installed by hand once, tridi then
updates with the system too.
</details>

Other ways:

| | Command |
|---|---|
| Nix, NixOS | `nix profile install github:rccnroll/tridi`, or the flake in the system's configuration (below) |
| Python, any distro | `pip install tridi` (the viewer only, no thumbnails) |
| Rust, any distro | `cargo install --locked tridi-cli` (the binary only, no thumbnails: see "With cargo" below) |

Then, once per user, set tridi up:

    tridi theme auto         # the viewer follows the desktop; or light, or dark (both Nord)

and raise the file manager's size limit (see [Thumbnails](#thumbnails-in-the-file-manager)).

<details>
<summary>What <code>tridi theme</code> does</summary>

It sets the viewer's theme (`auto` follows the desktop's light or dark;
the thumbnails are transparent and take no theme). It has to run once
whatever the theme: it writes tridi's thumbnailer entry to
`~/.local/share/thumbnailers/`, where it wins over f3d's (f3d, if
installed, claims glb, stl and obj too), makes tridi the default app for
these formats (`xdg-mime default`), sets up yazi and turns tridi on in
Dolphin: things a package can't do for its users. When an upgrade adds a
format, the viewer updates them the next time it opens. The package
itself clears every user's cached thumbnails of these formats on install
and upgrade; the first run of 3.3 also clears them and moves a saved light or dark to
auto. yazi's old previews are never read again (the plugin's cache key
changed).
</details>

<details>
<summary>Build a package from the repository</summary>

Each builds the committed HEAD:

    cd packaging/arch && makepkg -si     # Arch
    packaging/deb/build.sh               # .deb, in a Debian 12 container (podman)
    packaging/rpm/build.sh               # .rpm, in a manylinux container (podman)
</details>

<details>
<summary>NixOS: system-wide</summary>

With this repository as the flake input `tridi`:

    environment.systemPackages = [ tridi.packages.x86_64-linux.default ];
</details>

<details>
<summary>With cargo</summary>

    cargo install --locked tridi-cli

builds the `tridi` binary into `~/.cargo/bin` (`cargo install tridi`
doesn't: the crate `tridi` is the library). For STEP it uses the
system's OpenCASCADE (`opencascade` on Arch and Fedora, `libocct-*-dev` on
Debian/Ubuntu), or else compiles one in: about 10 minutes, with `cmake`
and a C++ compiler. cargo installs the binary only: no MIME types,
`.desktop` entry, man pages or shell completions. Without the MIME types
the file manager doesn't know `.pcd`, `.xyz` and the others, and
Nautilus's thumbnail sandbox doesn't see `$HOME`, so it can't run
`~/.cargo/bin/tridi`. For thumbnails and the desktop entry, use a package.
</details>

## Use

    tridi FILE [FILE ...]              # open files together
    tridi thumb IN OUT SIZE            # what the file manager runs
    tridi theme [auto|light|dark]      # show or switch the theme
    tridi clear-thumbnails [DIR ...]   # drop cached thumbnails of these formats

`--theme light|dark` overrides the saved theme for one run. `tridi --help`
(or `tridi thumb --help`, …) and `man tridi` have the examples, formats
and keys.

<details>
<summary>All the keys</summary>

Mouse:

| Mouse | Does |
|---|---|
| left drag / right or middle drag (or Shift + left drag) / wheel | orbit / pan / zoom |
| Shift + wheel | field of view |
| Alt + wheel | point size |
| double click on a point or a surface / on the background | orbit around it from now on / reset the view |
| Shift + click / Shift + right click | pick a point (on a mesh, of its surface, or on a scan shown as a sample: index `#-`) / take the last pick off |
| a click on a legend row / on its swatch | turn that file off and on / pick its color |
| the wheel on a legend row | that file's point size |
| a right click on a legend row | that file back to the all-files settings |

Keys (the number row: no keypad needed):

| Key | Does |
|---|---|
| `1` `3` `7` `9` | front, right, top, isometric view |
| `O` | orthographic or perspective |
| `H` `J` `K` `L` | orbit a step left, down, up, right (with Shift: pan) |
| `[` `]` | field of view |
| `R` | reset the view and the field of view (orthographic stays) |
| `+` `-` | point size |
| `C` | next color mode among the file's: auto, RGB, tint, normals, X, Y, Z, then each numeric field (intensity, …) |
| `W` `S` `B` | meshes: wireframe, flat or smooth, back faces |
| `N` | normals as lines (clouds with normals, meshes); the ones facing away in orange |
| `X` / `G` | axis triad / ground grid |
| `A` | all files off and on |
| `I` | hide the legend |
| `P` | show or hide the picks |
| `Delete` | take every pick off |
| `Ctrl+C` | over the picks panel the picks, anywhere else the view, as one line |
| `Ctrl+V` | paste a view copied with `Ctrl+C` |
| `F12` | screenshot of the scene: `tridi-YYYYMMDD-HHMMSS.png` in the current directory (`$XDG_PICTURES_DIR` or home if that is `/`), its path on stdout |
| `F11` or `Alt+Enter` | full screen |
| `?` or `F1` | show the keys |
| `Q` or `Esc` | quit (`Esc` closes the color picker first) |

`S` draws a mesh in its other shading: flat if it opened smooth; smooth if it
opened flat (an STL), across the faces that meet at under 30°, so a box keeps
its edges.

`+` `-`, Alt + wheel, `C`, `W`, `S`, `B` and `N` act on the file whose
legend row is under the mouse, or on all files anywhere else. A click on a
pick in the panel copies it, a right click takes it off.
</details>

A dim line bottom left says what differs from the start: orthographic, the
field of view, the point size, an orbit around a point, the grid's step.

One file is colored by height (Z); several files get one color each. A
file's own colors always win, and meshes keep their materials. glTF opens
Y-up, as its standard says; everything else Z-up. The window always
renders on the integrated GPU (never the NVIDIA one: waking it costs
seconds); `TRIDI_DEBUG=1` prints which device is used.

## From Python

`pip install tridi` (Linux x86_64) brings the viewer with it, STEP
included: nothing else to install. In place of Open3D's `draw_geometries`:

```python
import open3d as o3d
import tridi

pcd = o3d.io.read_point_cloud("scan.pcd")
tridi.show(pcd, "part.step")
```

numpy arrays and `(points, colors)` work too; see
[python/README.md](python/README.md).

## From Rust

The window is a crate too, for any Rust program on Linux:

```sh
cargo add tridi
```

then:

```rust
tridi::show(["scan.pcd", "part.step"])?;
```

Clouds a program computed go in through `tridi::Viewer`; how, and how to
build without STEP and OpenCASCADE, is in
[crates/tridi/README.md](crates/tridi/README.md). The point cloud readers
alone, with no window, are [tridi-formats](crates/tridi-formats).

## Develop

    cargo test                   # one test renders on llvmpipe (Mesa, no GPU)
    cargo run --release -p tridi-cli -- FILE

How the code is laid out, what CI checks, fuzzing, the commit style and how
a release is cut are in [CONTRIBUTING.md](CONTRIBUTING.md); what changed in
each release in [CHANGELOG.md](CHANGELOG.md). Security issues go through
[SECURITY.md](SECURITY.md), not the issues. The screenshots and GIFs come
from `scripts/samples.py`, `scripts/shoot.sh` and `scripts/record.sh`.

## History

1.0 was Python + Open3D launched by `uv`, with an f3d-drawn thumbnailer,
kept in dotfiles; this repository starts at 2.0, the Rust rewrite, which
dropped STEP until 2.2 brought it back (through OpenCASCADE since 2.8);
3.0 split it into crates, so the viewer works from other programs, and
3.1 brought it to Fedora, NixOS, Dolphin and yazi. Up to 2.2.0 it was
called pcdview (same tags, same history). The decisions along the way
are in [docs/history.md](docs/history.md).

## License

MIT or Apache-2.0, at your option: [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE).
