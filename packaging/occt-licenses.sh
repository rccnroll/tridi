#!/bin/sh
# OpenCASCADE is LGPL-2.1 and linked in: its license goes with the package.
# Usage, from the repo root: packaging/occt-licenses.sh DEST
# Copies occt-sys's two license files into DEST and prints occt-sys's directory.
set -eu
dest=${1:?usage: occt-licenses.sh DEST}
manifest=$(cargo metadata --format-version 1 --locked |
    grep -o '"manifest_path":"[^"]*/occt-sys-[^"]*/Cargo.toml"' | cut -d'"' -f4)
[ -n "$manifest" ] || { echo "occt-licenses: occt-sys not found in cargo metadata" >&2; exit 1; }
occt=$(dirname "$manifest")
mkdir -p "$dest"
cp "$occt/OCCT/LICENSE_LGPL_21.txt" "$occt/OCCT/OCCT_LGPL_EXCEPTION.txt" "$dest/"
echo "$occt"
