#!/bin/sh
# Builds the package repositories GitHub Pages serves, from one release's
# packages, signed with the key whose secret part is in $REPO_GPG_KEY:
#   REPO_GPG_KEY="$(cat signing-subkey.asc)" packaging/repo/build.sh DIST SITE
# DIST holds the release's .deb, .pkg.tar.zst and .rpm. SITE gets:
#   tridi.asc        the public key (this directory's), for users to import
#   install.sh       the one-line install (this directory's)
#   apt/             a flat APT repository, InRelease signed
#   arch/            a pacman repository, database and packages signed
#   rpm/             a dnf repository, repomd.xml and packages signed, and
#                    tridi.repo (this directory's) for /etc/yum.repos.d/
# Only the latest release: an update is all they're for. Runs in a Debian 13
# container (podman, or $DOCKER), the one place the key is imported.
# REPO_PUBLIC_KEY replaces tridi.asc, for a try with a throwaway key.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dist=$(cd "$1" && pwd)
mkdir -p "$2"
site=$(cd "$2" && pwd)
pub=${REPO_PUBLIC_KEY:-$here/tridi.asc}
docker=${DOCKER:-podman}
: "${REPO_GPG_KEY:?the signing key, armored}"

"$docker" run --rm -i -e REPO_GPG_KEY -v "$dist:/dist:ro" -v "$site:/site" \
  -v "$pub:/tridi.asc:ro" -v "$here/tridi.repo:/tridi.repo:ro" -v "$here/install.sh:/install.sh:ro" -e DEBIAN_FRONTEND=noninteractive docker.io/library/debian:13 sh -eu <<'EOF'
apt-get update -qq
apt-get install -y -qq --no-install-recommends apt-utils gnupg rpm createrepo-c \
  pacman-package-manager makepkg libarchive-tools zstd >/dev/null

export GNUPGHOME="$(mktemp -d)"
printf '%s\n' "$REPO_GPG_KEY" | gpg --batch --quiet --import
fpr=$(gpg --with-colons --show-keys /tridi.asc | awk -F: '/^fpr/ {print $10; exit}')
if ! gpg --batch --list-secret-keys "$fpr" >/dev/null 2>&1; then
  echo "REPO_GPG_KEY isn't the secret part of tridi.asc ($fpr)" >&2
  exit 1
fi
# gpg picks the signing subkey; the primary key is never here
sign() { gpg --batch --yes --quiet --local-user "$fpr" "$@"; }
cp /tridi.asc /install.sh /site/

# APT: Packages lists the .debs with their hashes, Release the hashes of
# Packages, InRelease is Release signed. Release is written outside the
# directory, or it would list itself.
mkdir -p /site/apt
cp /dist/*.deb /site/apt/
cd /site/apt
apt-ftparchive packages . > Packages
gzip -9kf Packages
apt-ftparchive -o APT::FTPArchive::Release::Origin=tridi \
  -o APT::FTPArchive::Release::Label=tridi release . > /tmp/Release
mv /tmp/Release Release
sign --clearsign -o InRelease Release
sign --armor --detach-sign -o Release.gpg Release

# pacman: each package signed, and the database
mkdir -p /site/arch
cp /dist/*.pkg.tar.zst /site/arch/
cd /site/arch
for p in *.pkg.tar.zst; do sign --detach-sign -o "$p.sig" "$p"; done
GPGKEY=$fpr repo-add -q --sign tridi.db.tar.gz ./*.pkg.tar.zst
# repo-add links tridi.db to tridi.db.tar.gz: Pages serves files, not links
for f in *; do
  if [ -L "$f" ]; then cp --remove-destination "$(readlink -f "$f")" "$f"; fi
done

# dnf: each rpm signed in its header, repodata/ lists them with their
# hashes, repomd.xml.asc signs repodata's index
mkdir -p /site/rpm
cp /dist/*.rpm /site/rpm/
cd /site/rpm
rpmsign --addsign --define "_gpg_name $fpr" ./*.rpm >/dev/null 2>&1
createrepo_c --quiet .
sign --armor --detach-sign -o repodata/repomd.xml.asc repodata/repomd.xml
# the same file the rpm installs in /etc/yum.repos.d/
cp /tridi.repo .

cd /site
find . -type f | sort
EOF
