#!/bin/sh
# Runs install.sh, as the README has users run it, in clean containers,
# against a SITE built by build.sh (served locally) or against Pages
# itself when SITE is its URL:
#   packaging/repo/test.sh SITE [DISTRO ...]
#   packaging/repo/test.sh https://rccnroll.github.io/tridi
# DISTRO: debian:12 debian:13 ubuntu:24.04 fedora:latest archlinux:base
# nixos/nix alpine:latest ubuntu:22.04 (all by default). Arch and NixOS run
# twice, Arch as CachyOS; alpine and ubuntu:22.04 must be turned away.
# A failing distro prints its output and stops.
set -eu
site=$1
shift
[ $# -gt 0 ] || set -- debian:12 debian:13 ubuntu:24.04 fedora:latest archlinux:base nixos/nix alpine:latest ubuntu:22.04
case $site in
  https://*) url=$site ;;
  *)
    url=http://127.0.0.1:8417
    python3 -m http.server -b 127.0.0.1 -d "$site" 8417 >/dev/null 2>&1 &
    server=$!
    trap 'kill $server' EXIT
    sleep 1 ;;
esac
log=$(mktemp)

# expanded inside the container
# shellcheck disable=SC2016
run='curl -fsSL $TRIDI_REPO/install.sh | sh'
for distro in "$@"; do
  case $distro in
    # too old for the .deb (glibc 2.35): turned away before touching apt
    ubuntu:22.04) script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      if out=\$($run 2>&1); then echo 'ubuntu 22.04 was let through'; exit 1; fi
      echo \"\$out\" | grep -q 'github.com/rccnroll/tridi#install'
      test ! -e /etc/apt/sources.list.d/tridi.sources
      echo 'turned away'" ;;
    # removed without purge, the repository must not break apt update
    debian:* | ubuntu:*) script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      $run && tridi --version > /tmp/v
      apt-get remove -y -qq tridi >/dev/null && apt-get update > /tmp/u 2>&1
      if grep -E '^(W|E|Err):' /tmp/u; then exit 1; fi
      cat /tmp/v" ;;
    fedora:*) script="$run && tridi --version" ;;
    # a real Arch has its keyring set up and its databases synced; the image hasn't
    archlinux:*) script="pacman-key --init >/dev/null 2>&1 && pacman-key --populate >/dev/null 2>&1
      pacman -Sy >/dev/null 2>&1
      sed -i 's/^ID=.*/ID=cachyos/; /^ID_LIKE=/d' /etc/os-release
      echo ID_LIKE=arch >> /etc/os-release
      $run > /tmp/o 2>&1 || { cat /tmp/o; exit 1; }
      $run >> /tmp/o 2>&1 || { cat /tmp/o; exit 1; }
      # tridi only: no system upgrade
      if grep -i 'full system upgrade' /tmp/o; then exit 1; fi
      test \"\$(grep -c '^\[tridi\]' /etc/pacman.conf)\" = 1
      tridi --version" ;;
    nixos/*) script="echo ID=nixos > /etc/os-release
      $run && $run && \$HOME/.nix-profile/bin/tridi --version" ;;
    alpine:*) script="apk add -q curl
      if out=\$($run 2>&1); then echo 'alpine was let through'; exit 1; fi
      echo \"\$out\" | grep -q 'github.com/rccnroll/tridi#install'
      echo 'turned away'" ;;
    *) echo "unknown distro $distro" >&2; exit 2 ;;
  esac
  printf '%s: ' "$distro"
  if podman run --rm --network host -e TRIDI_REPO="$url" \
    -e NIX_CONFIG='experimental-features = nix-command flakes' \
    "docker.io/$distro" sh -euc "$script" > "$log" 2>&1; then
    tail -1 "$log"
  else
    echo FAILED; cat "$log"; exit 1
  fi
done
