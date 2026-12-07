#!/bin/sh
# Installs tridi from a SITE built by build.sh, in clean containers, with
# the README's lines and a local server in place of GitHub Pages; or from
# Pages itself, when SITE is its URL:
#   packaging/repo/test.sh SITE [DISTRO ...]
#   packaging/repo/test.sh https://rccnroll.github.io/tridi
# DISTRO: debian:12 ubuntu:24.04 fedora:latest archlinux:base
# (all by default). Fails on any apt warning, so an unsigned or
# wrongly signed repository doesn't pass.
set -eu
site=$1
shift
[ $# -gt 0 ] || set -- debian:12 ubuntu:24.04 fedora:latest archlinux:base
pages=https://rccnroll.github.io/tridi
case $site in
  https://*) url=$site ;;
  *)
    url=http://127.0.0.1:8417
    python3 -m http.server -b 127.0.0.1 -d "$site" 8417 >/dev/null 2>&1 &
    server=$!
    trap 'kill $server' EXIT
    sleep 1 ;;
esac
fpr=$(curl -fsSL "$url/tridi.asc" | gpg --with-colons --show-keys | awk -F: '/^fpr/ {print $10; exit}')

for distro in "$@"; do
  case $distro in
    debian:* | ubuntu:*) script='
      apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null
      install -d /etc/apt/keyrings
      curl -fsSLo /etc/apt/keyrings/tridi.asc $URL/tridi.asc
      printf "Types: deb\nURIs: %s/apt/\nSuites: ./\nSigned-By: /etc/apt/keyrings/tridi.asc\n" $URL > /etc/apt/sources.list.d/tridi.sources
      apt-get update > /tmp/update 2>&1 || { cat /tmp/update; exit 1; }
      if grep -E "^(W|E|Err):" /tmp/update; then exit 1; fi
      apt-get install -y -qq tridi >/dev/null' ;;
    fedora:*) script='
      curl -fsSL $URL/rpm/tridi.repo | sed "s|$PAGES|$URL|" > /etc/yum.repos.d/tridi.repo
      dnf install -y -q tridi >/dev/null
      rpm -K /var/cache/libdnf5/tridi-*/packages/tridi-*.rpm 2>/dev/null || true' ;;
    archlinux:*) script='
      pacman-key --init >/dev/null 2>&1 && pacman-key --populate >/dev/null 2>&1
      curl -fsSLo /tmp/tridi.asc $URL/tridi.asc
      pacman-key --add /tmp/tridi.asc >/dev/null 2>&1 && pacman-key --lsign-key $FPR >/dev/null 2>&1
      printf "\n[tridi]\nServer = %s/arch\n" $URL >> /etc/pacman.conf
      pacman -Syu --noconfirm --needed tridi 2>&1 | grep -iE "signature|error|tridi" || true' ;;
    *) echo "unknown distro $distro" >&2; exit 2 ;;
  esac
  printf '%s: ' "$distro"
  podman run --rm --network host -e DEBIAN_FRONTEND=noninteractive -e URL=$url -e PAGES=$pages -e FPR="$fpr" \
    "docker.io/library/$distro" sh -euc "$script
      tridi --version"
done
