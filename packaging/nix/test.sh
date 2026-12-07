#!/bin/sh
# The flake built and tried in a clean Nix container, from the committed
# HEAD: `nix profile install`, then thumbnails of STEP, PCD and GLB drawn
# by the installed tridi on Mesa's llvmpipe. Writes flake.lock back to the
# checkout if it had none.
#   packaging/nix/test.sh
set -eu
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
src=$(mktemp -d)
trap 'rm -rf "$src"' EXIT
git -C "$repo" archive HEAD | tar -x -C "$src"
podman run --rm -v "$src:/src" -v tridi-nix:/nix -w /src docker.io/nixos/nix:latest sh -ec '
    export NIX_CONFIG="experimental-features = nix-command flakes"
    nix flake lock path:/src
    nix profile install path:/src#tridi
    export PATH=$HOME/.nix-profile/bin:$PATH
    tridi --version
    entry=$HOME/.nix-profile/share/thumbnailers/tridi.thumbnailer
    grep "^Exec=/nix/store/.*/bin/tridi thumb %i %o %s$" "$entry"
    ls $HOME/.nix-profile/share/mime/packages/tridi.xml $HOME/.nix-profile/share/applications/io.github.rccnroll.tridi.desktop
    # what hardware.graphics puts under /run/opengl-driver on NixOS
    mesa=$(nix build --inputs-from path:/src nixpkgs#mesa --no-link --print-out-paths | head -1)
    export __EGL_VENDOR_LIBRARY_FILENAMES=$mesa/share/glvnd/egl_vendor.d/50_mesa.json
    for f in cube.step assembly.step rgb_ascii.pcd open3d_box.glb; do
        tridi thumb tests/data/$f /tmp/$f.png 256
        echo "ok $f $(wc -c < /tmp/$f.png) bytes"
    done'
# the lock the container made, if the checkout had none
[ -f "$repo/flake.lock" ] || cp "$src/flake.lock" "$repo/flake.lock"
