#!/bin/sh
# Runs install.sh, as the README has users run it, in clean containers,
# against a SITE built by build.sh (served locally) or against Pages
# itself when SITE is its URL:
#   packaging/repo/test.sh SITE [DISTRO ...]
#   packaging/repo/test.sh https://rccnroll.github.io/tridi
# DISTRO: debian:12 debian:13 ubuntu:24.04 ubuntu:26.04 fedora:latest
# archlinux:base silverblue doas nixos/nix tty alpine:latest ubuntu:22.04
# (all by default).
# Each installs, checks, then --uninstall and checks nothing's left; Arch
# and NixOS install twice, Arch as CachyOS and without a system upgrade;
# silverblue is Fedora Atomic; doas runs Arch through doas in a terminal;
# tty runs on Debian 12 in a terminal, with --theme; alpine and
# ubuntu:22.04 must be turned away. A failing distro prints its output.
set -eu
site=$1
shift
[ $# -gt 0 ] || set -- debian:12 debian:13 ubuntu:24.04 ubuntu:26.04 fedora:latest archlinux:base silverblue doas nixos/nix tty alpine:latest ubuntu:22.04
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
run='curl -fsSL $TRIDI_REPO/install.sh | sh -s --'
# shellcheck disable=SC2016
turned_away='if out=$('"$run"' 2>&1); then echo "let through"; exit 1; fi
  echo "$out" | grep -q "github.com/rccnroll/tridi#install"
  echo "turned away"'
for distro in "$@"; do
  image=docker.io/$distro
  case $distro in
    ubuntu:22.04) script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      $turned_away
      test ! -e /etc/apt/sources.list.d/tridi.sources" ;;
    alpine:*) script="apk add -q curl
      $turned_away" ;;
    # removed without purge, the repository must not break apt update
    debian:* | ubuntu:*) script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      $run && tridi --version > /tmp/v
      apt-get remove -y -qq tridi >/dev/null && apt-get update > /tmp/u 2>&1
      if grep -E '^(W|E|Err):' /tmp/u; then exit 1; fi
      $run --uninstall
      test ! -e /etc/apt/sources.list.d/tridi.sources && test ! -e /etc/apt/keyrings/tridi.asc
      ! command -v tridi
      cat /tmp/v" ;;
    fedora:*) script="$run && tridi --version > /tmp/v
      $run --uninstall
      test ! -e /etc/yum.repos.d/tridi.repo && ! rpm -q tridi && ! rpm -q gpg-pubkey --qf '%{SUMMARY}\n' | grep -q tridi
      cat /tmp/v" ;;
    # a real Arch has its keyring set up and its databases synced; the image hasn't
    archlinux:*) script="pacman-key --init >/dev/null 2>&1 && pacman-key --populate >/dev/null 2>&1
      pacman -Sy >/dev/null 2>&1
      sed -i 's/^ID=.*/ID=cachyos/; /^ID_LIKE=/d' /etc/os-release
      echo ID_LIKE=arch >> /etc/os-release
      $run -v > /tmp/o 2>&1 || { cat /tmp/o; exit 1; }
      $run -v >> /tmp/o 2>&1 || { cat /tmp/o; exit 1; }
      # tridi only: no system upgrade
      if grep -i 'full system upgrade' /tmp/o; then exit 1; fi
      test \"\$(grep -c '^\[tridi\]' /etc/pacman.conf)\" = 1
      tridi --version > /tmp/v
      $run --uninstall
      ! grep -q tridi /etc/pacman.conf && ! pacman -Q tridi
      cat /tmp/v" ;;
    # Fedora Atomic; in a container rpm-ostree installs at once, no reboot
    silverblue) image=quay.io/fedora/fedora-silverblue:latest
      script="touch /run/ostree-booted
      $run > /tmp/o && grep -q 'added to the system image' /tmp/o
      $run > /tmp/o && grep -q 'is installed' /tmp/o
      tridi --version > /tmp/v
      $run --uninstall
      ! ls /etc/yum.repos.d/tridi.repo* /etc/pki/rpm-gpg/tridi.asc 2>/dev/null && ! rpm -q tridi
      cat /tmp/v" ;;
    # through doas (nopass, so it doesn't ask): the spinner shows
    doas) image=docker.io/library/archlinux:base
      script="pacman-key --init >/dev/null 2>&1 && pacman-key --populate >/dev/null 2>&1
      pacman -Sy --noconfirm --needed opendoas >/dev/null 2>&1
      useradd -m u && echo 'permit nopass u' > /etc/doas.conf
      su u -c \"LANG=C.UTF-8 TERM=xterm-256color script -qec '$run' /dev/null\" > /tmp/o
      grep -q '⠋' /tmp/o && grep -q '▀█▀' /tmp/o
      tridi --version" ;;
    nixos/*) script="echo ID=nixos > /etc/os-release
      $run
      $run
      \$HOME/.nix-profile/bin/tridi --version > /tmp/v
      $run --uninstall
      test ! -e \$HOME/.nix-profile/bin/tridi
      cat /tmp/v" ;;
    # colors, spinner and the logo in a terminal (script gives it one)
    tty) image=docker.io/library/debian:12
      script="apt-get update -qq && apt-get install -y -qq curl >/dev/null
      LANG=C.UTF-8 TERM=xterm-256color script -qec '$run --theme dark' /dev/null > /tmp/o
      grep -q '✓' /tmp/o && grep -q '▀█▀' /tmp/o && grep -q 'Theme set to dark' /tmp/o
      tridi --version" ;;
    *) echo "unknown distro $distro" >&2; exit 2 ;;
  esac
  printf '%s: ' "$distro"
  if podman run --rm --network host -e TRIDI_REPO="$url" \
    -e NIX_CONFIG='experimental-features = nix-command flakes' \
    "$image" sh -euc "$script" > "$log" 2>&1; then
    tail -1 "$log"
  else
    echo FAILED; cat "$log"; exit 1
  fi
done
