#!/bin/sh
# Installs tridi, and the package repository that keeps it updated:
#   curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh
# Debian, Ubuntu, Fedora, Arch and their derivatives get tridi's signed
# repository and the package from it, so it updates with the system
# (apt upgrade, dnf upgrade, pacman -Syu); NixOS gets the flake.
# It does what https://github.com/rccnroll/tridi#install says by hand.
# Everything is in main, run on the last line: a cut download runs nothing.
set -eu

main() {
  repo=${TRIDI_REPO:-https://rccnroll.github.io/tridi}
  readme=https://github.com/rccnroll/tridi#install

  if [ "$(uname -m)" != x86_64 ]; then
    fail "tridi is built for x86_64 only, this is $(uname -m)"
  fi
  [ -r /etc/os-release ] || fail "can't tell which Linux this is (no /etc/os-release)"
  # shellcheck disable=SC1091
  . /etc/os-release
  family=
  for id in ${ID:-} ${ID_LIKE:-}; do
    case $id in
      debian | ubuntu) family=apt ;;
      fedora) family=dnf ;;
      arch) family=pacman ;;
      nixos) family=nix ;;
    esac
    [ -z "$family" ] || break
  done
  [ -n "$family" ] || fail "no tridi package for ${PRETTY_NAME:-this system} yet"

  if [ "$family" = nix ]; then
    say "installing tridi from its flake, for this user"
    nix --extra-experimental-features "nix-command flakes" profile install github:rccnroll/tridi
    say "done; updates: nix profile upgrade tridi"
    say "for every user instead, in a flake-based configuration.nix:"
    say "  inputs.tridi.url = \"github:rccnroll/tridi\";"
    say "  environment.systemPackages = [ inputs.tridi.packages.x86_64-linux.default ];"
    next_step
    return
  fi

  if [ "$(id -u)" = 0 ]; then
    sudo=
  elif command -v sudo >/dev/null; then
    sudo=sudo
    say "sudo will ask for your password, to add tridi's repository and install it"
  else
    fail "run this as root, or install sudo"
  fi

  case $family in
    apt)
      say "adding tridi's repository to apt"
      curl -fsSL "$repo/tridi.asc" | $sudo tee /usr/share/keyrings/tridi.asc >/dev/null
      # the same file the .deb installs
      printf 'Types: deb\nURIs: %s/apt/\nSuites: ./\nSigned-By: /usr/share/keyrings/tridi.asc\n' "$repo" |
        $sudo tee /etc/apt/sources.list.d/tridi.sources >/dev/null
      $sudo apt-get update -q
      # the package ships tridi.sources too: keep the one just written
      $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -q \
        -o Dpkg::Options::=--force-confold tridi
      ;;
    dnf)
      say "adding tridi's repository to dnf"
      curl -fsSL "$repo/rpm/tridi.repo" |
        sed "s|https://rccnroll.github.io/tridi|$repo|" |
        $sudo tee /etc/yum.repos.d/tridi.repo >/dev/null
      $sudo dnf install -y tridi
      ;;
    pacman)
      say "adding tridi's repository to pacman"
      tmp=$(mktemp -d)
      curl -fsSL "$repo/tridi.asc" -o "$tmp/tridi.asc"
      $sudo pacman-key --add "$tmp/tridi.asc"
      # trusted as much as this script: both come from $repo over https
      fpr=$(gpg --homedir "$tmp" --with-colons --show-keys "$tmp/tridi.asc" | awk -F: '/^fpr/ {print $10; exit}')
      $sudo pacman-key --lsign-key "$fpr"
      rm -rf "$tmp"
      if ! grep -q '^\[tridi\]' /etc/pacman.conf; then
        printf '\n[tridi]\nServer = %s/arch\n' "$repo" | $sudo tee -a /etc/pacman.conf >/dev/null
      fi
      # Arch doesn't do partial upgrades: the repository comes with -Syu
      $sudo pacman -Syu --noconfirm --needed tridi
      ;;
  esac
  say "done; tridi updates with the system from now on"
  next_step
}

say() { printf '==> %s\n' "$*"; }

fail() {
  printf 'tridi: %s.\nSee %s for the other ways to install it.\n' "$1" "$readme" >&2
  exit 1
}

next_step() {
  say "once per user, pick the theme (viewer, thumbnails, default app):"
  say "  tridi theme light     or     tridi theme dark"
}

main "$@"
