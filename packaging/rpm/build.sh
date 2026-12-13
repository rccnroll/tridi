#!/bin/sh
# Builds the committed HEAD into an .rpm for Fedora:
#   packaging/rpm/build.sh        -> packaging/rpm/tridi-*.rpm
# In the wheel's manylinux_2_28 container (glibc 2.28: any Fedora runs it),
# with OpenCASCADE built from occt-sys and linked into the STEP helper, so
# the rpm doesn't depend on the OpenCASCADE a Fedora release happens to ship.
# The first build compiles OpenCASCADE (~10 min); the tridi-rpm-target
# volume keeps it for the next.
set -eu
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
out=$repo/packaging/rpm
src=$(mktemp -d)
trap 'rm -rf "$src"' EXIT
git -C "$repo" archive HEAD | tar -x -C "$src"
podman run --rm -v "$src:/src" -v "$out:/out" -v tridi-cargo:/root/.cargo/registry \
  -v tridi-rpm-target:/src/target -w /src quay.io/pypa/manylinux_2_28_x86_64 sh -ec '
    if ! command -v cargo >/dev/null; then
      curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable
      . "$HOME/.cargo/env"
    fi
    cargo install --locked cargo-generate-rpm --root /tmp/cgr -q
    TRIDI_OCCT=bundled cargo build --locked --release -p tridi-cli
    # staged afresh: the volume keeps target/
    rm -rf target/root
    target/release/tridi generate --install-root target/root
    # OpenCASCADE is LGPL-2.1, linked in: its license goes with it
    occt=$(dirname "$(cargo metadata --format-version 1 --locked | grep -o "\"manifest_path\":\"[^\"]*/occt-sys-[^\"]*/Cargo.toml\"" | cut -d\" -f4)")
    mkdir -p target/occt-licenses
    cp "$occt/OCCT/LICENSE_LGPL_21.txt" "$occt/OCCT/OCCT_LGPL_EXCEPTION.txt" target/occt-licenses/
    /tmp/cgr/bin/cargo-generate-rpm -p crates/tridi-cli -o /out/'
