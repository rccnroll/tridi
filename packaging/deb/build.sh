#!/bin/sh
# Builds the committed HEAD into a .deb for Debian 12 and 13, Ubuntu 24.04
# and later:
#   packaging/deb/build.sh        -> packaging/deb/tridi_*.deb
# In a Debian 12 container, so the binary needs glibc 2.36 at most, with
# OpenCASCADE built from occt-sys and linked into the STEP helper, as in the
# rpm: no dependency on the OpenCASCADE each release ships (7.6, 7.8).
# The first build compiles OpenCASCADE (~10 min); the tridi-deb-target
# volume keeps it for the next.
set -eu
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
out=$repo/packaging/deb
src=$(mktemp -d)
trap 'rm -rf "$src"' EXIT
git -C "$repo" archive HEAD | tar -x -C "$src"
podman run --rm -v "$src:/src" -v "$out:/out" -v tridi-cargo:/usr/local/cargo/registry \
  -v tridi-deb-target:/src/target -w /src docker.io/library/rust:1-bookworm sh -ec '
    # cmake and g++ build OpenCASCADE (occt-sys); KIO 5, for Dolphin (packaging/kde/)
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends cmake g++ extra-cmake-modules \
      qtbase5-dev libkf5kio-dev >/dev/null
    cargo install --locked cargo-deb --root /tmp/cd -q
    TRIDI_OCCT=bundled cargo build --locked --release
    # staged afresh (the volume keeps target/); Debian zsh reads vendor-completions
    rm -rf target/root
    target/release/tridi generate --install-root target/root
    mv target/root/usr/share/zsh/site-functions target/root/usr/share/zsh/vendor-completions
    # OpenCASCADE is LGPL-2.1, linked in: its license goes with it
    packaging/occt-licenses.sh target/occt-licenses >/dev/null
    cmake -S packaging/kde -B target/kde -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr >/dev/null
    cmake --build target/kde >/dev/null
    DESTDIR=$PWD/target/kde-root cmake --install target/kde >/dev/null
    /tmp/cd/bin/cargo-deb -p tridi-cli --no-build --output /out/'
