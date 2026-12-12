#!/bin/sh
# Dolphin's thumbnails of our formats, without a desktop: in a container,
# KIO is asked for them the way Dolphin asks (preview.cpp), before and after
# `tridi theme auto`, which must also add ours to a Previews list saved in
# dolphinrc. Thumbnails have no theme, so both runs must give the same PNGs.
#   packaging/kde/test/run.sh kf5 packaging/deb/tridi_*.deb      Kubuntu 24.04: the KDE 5 plugin
#   packaging/kde/test/run.sh kf6 packaging/arch/tridi-*.pkg.tar.zst   KDE 6: the .thumbnailer entry
# The thumbnails land in packaging/kde/test/out/ (ignored).
set -eu
kind=$1
pkg=$(realpath "$2")
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
out=$here/out/$kind
rm -rf "$out"
mkdir -p "$out"

case $kind in
kf5)
    image=docker.io/library/ubuntu:24.04
    setup='apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends /pkg/'"${pkg##*/}"' \
          kio-extras cmake g++ make extra-cmake-modules qtbase5-dev libkf5kio-dev >/dev/null'
    qt=5 ;;
kf6)
    image=docker.io/library/archlinux:latest
    setup='pacman -Syu --noconfirm >/dev/null
        pacman -U --noconfirm /pkg/'"${pkg##*/}"' >/dev/null
        pacman -S --noconfirm --needed kio kio-extras cmake gcc make extra-cmake-modules >/dev/null'
    qt=6 ;;
*)
    echo "usage: run.sh kf5|kf6 PACKAGE" >&2
    exit 64 ;;
esac

podman run --rm -v "$(dirname "$pkg"):/pkg:ro" -v "$here:/test:ro" -v "$repo/tests/data:/data:ro" -v "$out:/out" \
    "$image" sh -ec "
    $setup
    cmake -S /test -B /tmp/preview -DQT_MAJOR_VERSION=$qt >/dev/null
    cmake --build /tmp/preview >/dev/null
    export QT_QPA_PLATFORM=offscreen
    files='/data/cube.step /data/assembly.step /data/rgb_ascii.pcd /data/open3d_box.glb'
    mkdir -p /out/before /out/after
    /tmp/preview/preview /out/before \$files
    # a Previews list saved before tridi was installed: tridi theme adds ours
    mkdir -p ~/.config
    printf '[PreviewSettings]\nPlugins=imagethumbnail\n' > ~/.config/dolphinrc
    tridi theme auto
    grep -x 'Plugins=imagethumbnail,tridithumbnail,tridi' ~/.config/dolphinrc
    /tmp/preview/preview /out/after \$files
    for f in /out/before/*.png; do
        [ \"\$(md5sum < \"\$f\")\" = \"\$(md5sum < \"/out/after/\${f##*/}\")\" ] || { echo \"\${f##*/}: differs after tridi theme auto\"; exit 1; }
    done
    # transparent: the PNG's colour type (byte 25) is 6, RGBA
    for f in /out/after/*.png; do
        [ \"\$(od -An -tu1 -j25 -N1 \"\$f\" | tr -d ' ')\" = 6 ] || { echo \"\${f##*/}: no alpha channel\"; exit 1; }
    done
    echo 'thumbnails are the same before and after'
"
