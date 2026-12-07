#!/bin/sh
# Runs install.sh, as the README has users run it, in clean containers,
# against a SITE built by build.sh (served locally) or against Pages
# itself when SITE is its URL:
#   packaging/repo/test.sh SITE [DISTRO ...]
#   packaging/repo/test.sh https://rccnroll.github.io/tridi
# DISTRO: debian:12 debian:13 ubuntu:24.04 fedora:latest archlinux:base
# nixos/nix alpine:latest (all by default). Arch runs as CachyOS, twice;
# alpine must be turned away. A failing distro prints its output and stops.
set -eu
site=$1
shift
[ $# -gt 0 ] || set -- debian:12 debian:13 ubuntu:24.04 fedora:latest archlinux:base nixos/nix alpine:latest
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
    debian:* | ubuntu:*) script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      $run && tridi --version" ;;
    fedora:*) script="$run && tridi --version" ;;
    # a real Arch has its keyring set up at install; the image hasn't
    archlinux:*) script="pacman-key --init >/dev/null 2>&1 && pacman-key --populate >/dev/null 2>&1
      sed -i 's/^ID=.*/ID=cachyos/; /^ID_LIKE=/d' /etc/os-release
      echo ID_LIKE=arch >> /etc/os-release
      $run && $run
      test \"\$(grep -c '^\[tridi\]' /etc/pacman.conf)\" = 1
      tridi --version" ;;
    nixos/*) script="echo ID=nixos > /etc/os-release
      $run && \$HOME/.nix-profile/bin/tridi --version" ;;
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
