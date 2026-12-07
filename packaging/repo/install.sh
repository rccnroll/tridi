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
    nix() { command nix --extra-experimental-features "nix-command flakes" "$@"; }
    if nix profile list --json | grep -q '"tridi":'; then
      say "upgrading tridi's flake, for this user"
      nix profile upgrade tridi
    else
      say "installing tridi from its flake, for this user"
      nix profile install github:rccnroll/tridi
    fi
    say "done; updates: nix profile upgrade tridi"
    say "for every user instead, in a flake-based configuration.nix:"
    say "  inputs.tridi.url = \"github:rccnroll/tridi\";"
    say "  environment.systemPackages = [ inputs.tridi.packages.x86_64-linux.default ];"
    next_step
    return
  fi

  # the .deb is built on Debian 12: Ubuntu 22.04 and its derivatives (Mint
  # 21, Pop!_OS 22.04) are older; turned away before anything is written
  if [ "$family" = apt ]; then
    glibc=$(getconf GNU_LIBC_VERSION | awk '{print $2}')
    if ! echo "$glibc" | awk -F. '{exit !($1 > 2 || ($1 == 2 && $2 >= 36))}'; then
      fail "the .deb needs glibc 2.36 (Debian 12, Ubuntu 24.04) or later, this system has $glibc"
    fi
  fi

  if [ "$(id -u)" = 0 ]; then
    sudo=
  elif command -v sudo >/dev/null; then
    sudo=sudo
    say "sudo will ask for your password, to add tridi's repository and install it"
  else
    fail "run this as root, or install sudo"
  fi

  # downloads land here first, so a failed one stops the script (set -e)
  # instead of leaving an empty file in /etc
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  case $family in
    apt)
      say "adding tridi's repository to apt"
      curl -fsSL "$repo/tridi.asc" -o "$tmp/tridi.asc"
      # the same files the .deb installs, both conffiles
      printf 'Types: deb\nURIs: %s/apt/\nSuites: ./\nSigned-By: /etc/apt/keyrings/tridi.asc\n' "$repo" > "$tmp/tridi.sources"
      $sudo install -D -m 644 "$tmp/tridi.asc" /etc/apt/keyrings/tridi.asc
      $sudo install -m 644 "$tmp/tridi.sources" /etc/apt/sources.list.d/tridi.sources
      $sudo apt-get update -q
      # keep the files just written over the package's, if they differ
      $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -q \
        -o Dpkg::Options::=--force-confold tridi
      ;;
    dnf)
      say "adding tridi's repository to dnf"
      curl -fsSL "$repo/rpm/tridi.repo" -o "$tmp/tridi.repo"
      sed -i "s|https://rccnroll.github.io/tridi|$repo|" "$tmp/tridi.repo"
      $sudo install -m 644 "$tmp/tridi.repo" /etc/yum.repos.d/tridi.repo
      $sudo dnf install -y tridi
      ;;
    pacman)
      say "adding tridi's repository to pacman"
      curl -fsSL "$repo/tridi.asc" -o "$tmp/tridi.asc"
      $sudo pacman-key --add "$tmp/tridi.asc"
      # trusted as much as this script: both come from $repo over https
      fpr=$(gpg --homedir "$tmp" --with-colons --show-keys "$tmp/tridi.asc" | awk -F: '/^fpr/ {print $10; exit}')
      $sudo pacman-key --lsign-key "$fpr"
      if ! grep -q '^\[tridi\]' /etc/pacman.conf; then
        printf '\n[tridi]\nServer = %s/arch\n' "$repo" | $sudo tee -a /etc/pacman.conf >/dev/null
      fi
      # tridi alone, as `pacman -S` does, without -Syu: a config naming
      # only [tridi] refreshes tridi's database and leaves Arch's alone
      # (refreshing those without upgrading would be a partial upgrade)
      printf '[options]\nArchitecture = auto\nSigLevel = Required DatabaseOptional\n[tridi]\nServer = %s/arch\n' "$repo" > "$tmp/pacman.conf"
      $sudo pacman -Sy --config "$tmp/pacman.conf" --noconfirm
      $sudo pacman -S --needed --noconfirm tridi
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
