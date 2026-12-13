#!/bin/sh
# The .rpm installed with dnf in a clean Fedora, nothing else added, then
# thumbnails of STEP, PCD and GLB drawn by the installed tridi on Mesa's
# llvmpipe: what packaging/rpm/build.sh made, as a colleague would get it.
#   packaging/rpm/test.sh packaging/rpm/tridi-*.rpm [fedora:42]
set -eu
rpm=$(realpath "$1")
image=registry.fedoraproject.org/${2:-fedora:latest}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
podman run --rm -v "$(dirname "$rpm"):/pkg:ro" -v "$repo/tests/data:/data:ro" "$image" sh -ec "
    # the container image skips docs (tsflags=nodocs); a desktop Fedora installs them
    dnf install -y -q --setopt=tsflags= /pkg/${rpm##*/} >/dev/null
    tridi --version
    rpm -q --requires tridi | grep -v '^rpmlib'
    # every file the installed tridi stages, where the other packages put it
    tridi generate --install-root /tmp/root
    cd /tmp/root/usr/share && find . ! -type d | while read -r f; do
        test -e /usr/share/\$f || { echo \"missing /usr/share/\$f\"; exit 1; }
    done && cd /
    test -f /usr/share/licenses/tridi/opencascade/LICENSE_LGPL_21.txt
    for f in cube.step assembly.step rgb_ascii.pcd open3d_box.glb; do
        tridi thumb /data/\$f /tmp/\$f.png 256
        echo \"ok \$f \$(wc -c < /tmp/\$f.png) bytes\"
    done"
