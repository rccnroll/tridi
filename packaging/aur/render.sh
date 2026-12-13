#!/bin/sh
# The AUR PKGBUILD for a release, on stdout, from packaging/arch/PKGBUILD
# (or the file given): it builds the tag's tarball, not this repo's HEAD.
#   packaging/aur/render.sh VERSION SHA256 [PKGBUILD]
# SHA256 is the tarball's: curl -fsSL $url/archive/vVERSION.tar.gz | sha256sum
set -eu

[ $# -ge 2 ] || { echo "usage: $0 VERSION SHA256 [PKGBUILD]" >&2; exit 2; }
arch=${3:-$(dirname "$0")/../arch/PKGBUILD}

# fails if a line it rewrites is gone from the arch PKGBUILD
awk -v ver="$1" -v sha="$2" '
  NR == 1 { print "# Maintainer: Rocco Caccioppoli <caccioppolirocco@gmail.com>"
            print "# The AUR package: builds a release tag. packaging/arch/ builds this repo'"'"'s HEAD."
            n++; next }
  NR == 2 { next }
  /^pkgver=/ { print "pkgver=" ver; n++; next }
  /^makedepends=/ { print "makedepends=('"'"'cargo'"'"')"; n++; next }
  /^source=/ { print "source=(\"$pkgname-$pkgver.tar.gz::$url/archive/v$pkgver.tar.gz\")"; n++; next }
  /^sha256sums=/ { print "sha256sums=('"'"'" sha "'"'"')"; n++; next }
  # pkgver() reads git describe: the tarball has no history
  /^# the tag:/ { next }
  /^pkgver\(\) \{/ { body = 1; n++; next }
  body { if (/^}/) { body = 0; blank = 1 }; next }
  blank { blank = 0; if (/^$/) next }
  /^  cd tridi$/ { print "  cd \"$pkgname-$pkgver\""; next }
  { print }
  END { if (n != 6) { print "render.sh: packaging/arch/PKGBUILD changed shape" > "/dev/stderr"; exit 1 } }
' "$arch"
