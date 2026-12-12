#!/bin/sh
# Installs tridi, and the package repository that keeps it updated:
#
#   curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh
#   curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh -s -- --theme dark
#
# Debian, Ubuntu, Fedora, Arch and their derivatives get tridi's signed
# repository and the package from it, so tridi updates with the system
# (apt upgrade, dnf upgrade, pacman -Syu); NixOS gets the flake. Running it
# again updates tridi. It does what https://github.com/rccnroll/tridi#install
# says by hand; --help lists the options.
#
# Environment: NO_COLOR (plain output), TRIDI_REPO (another copy of the
# repository, for tests).
#
# Everything is in main, run on the last line: a cut download runs nothing.
set -eu

main() {
  repo=${TRIDI_REPO:-https://rccnroll.github.io/tridi}
  readme=https://github.com/rccnroll/tridi#install
  issues=https://github.com/rccnroll/tridi/issues
  theme='' verbose='' uninstall='' sudo='' log=''
  while [ $# -gt 0 ]; do
    case $1 in
      --theme) [ $# -gt 1 ] || usage_error "--theme needs auto, light or dark"; theme=$2; shift ;;
      --theme=*) theme=${1#--theme=} ;;
      --verbose | -v) verbose=1 ;;
      --uninstall) uninstall=1 ;;
      --help | -h) usage; return ;;
      *) usage_error "unknown option $1" ;;
    esac
    shift
  done
  case $theme in "" | auto | light | dark) ;; *) usage_error "--theme is auto, light or dark, not $theme" ;; esac

  setup_output
  tmp=$(mktemp -d)
  log="$tmp/install.log"
  : > "$log"
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM

  detect
  if [ -n "$uninstall" ]; then header uninstaller; else header installer; fi
  if [ "$family" = nix ]; then
    nix_main
    return
  fi
  get_root
  if [ "$family" = ostree ]; then
    ostree_main
    return
  fi
  if [ -n "$uninstall" ]; then
    "${family}_uninstall"
    done_line "tridi, its repository and its key removed"
    printf '\n'
    return
  fi

  old=$(installed_version)
  step "Downloading tridi's key" fetch "$repo/tridi.asc" "$tmp/tridi.asc"
  "${family}_repo"
  done_line "Repository added" "${repo#https://}"
  if [ -n "$old" ]; then
    step "Updating tridi $old" "${family}_install"
  else
    step "Installing tridi" "${family}_install"
  fi
  new=$(installed_version)
  [ -n "$new" ] || fail "tridi didn't install"
  case $old in
    "$new") done_line "tridi $new is up to date" "updates come with $updates" ;;
    '') done_line "tridi $new installed" "updates come with $updates" ;;
    *) done_line "tridi updated, $old → $new" "updates come with $updates" ;;
  esac
  set_theme
  outro
}

usage() {
  cat <<EOF
Installs tridi, and the package repository that keeps it updated.

  curl -fsSL https://rccnroll.github.io/tridi/install.sh | sh -s -- [options]

Options:
  --theme auto|light|dark  also set the viewer's theme (auto follows the desktop)
  --verbose, -v            show what apt, dnf or pacman print
  --uninstall              remove tridi, its repository and its key
  --help, -h               this help

Debian 12+, Ubuntu 24.04+, Fedora (also Atomic), Arch and their derivatives, NixOS.
Other ways to install: $readme
EOF
}

usage_error() {
  printf 'tridi installer: %s (see --help)\n' "$1" >&2
  exit 2
}

# ============================================ Output ============================================

# Colors and the spinner only for a terminal: not into a file or a pipe,
# not with NO_COLOR, not on TERM=dumb. ASCII symbols outside a UTF-8 locale.
setup_output() {
  tty=
  if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ]; then
    tty=1
  fi
  if [ -n "$tty" ]; then
    bold='\033[1m' dim='\033[2m' red='\033[31m' green='\033[32m' yellow='\033[33m'
    frost='\033[38;5;110m' reset='\033[0m'
  else
    bold='' dim='' red='' green='' yellow='' frost='' reset=''
  fi
  # shellcheck disable=SC1003 # the backslash frame
  case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *UTF-8* | *utf-8* | *utf8* | *UTF8*) ok='✓' arrow='→' cross='✗' frames='⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏' ;;
    *) ok='+' arrow='>' cross='x' frames='| / - \' ;;
  esac
}

header() {
  printf '\n  %btridi%b %b%s · %s (%s)%b\n\n' "$bold$frost" "$reset" "$dim" "$1" "$distro" "$family" "$reset"
}

info() { printf '  %b%s%b %s\n' "$frost" "$arrow" "$reset" "$1"; }
warn() { printf '  %b!%b %s\n' "$yellow" "$reset" "$1"; }

# done_line TEXT [DETAIL]
done_line() {
  printf '  %b%s%b %-26s %b%s%b\n' "$green" "$ok" "$reset" "$1" "$dim" "${2:-}" "$reset"
}

# fail MESSAGE: the message, the end of the log and where the whole log is
fail() {
  printf '  %b%s %s%b\n' "$red" "$cross" "$1" "$reset" >&2
  if [ -s "${log:-}" ]; then
    printf '%b\n' "$dim" >&2
    tail -n 25 "$log" | sed 's/^/    /' >&2
    keep=$(mktemp "${TMPDIR:-/tmp}/tridi-install.XXXXXX")
    cp "$log" "$keep"
    printf '%b\n  the whole log: %s\n' "$reset" "$keep" >&2
  fi
  printf '  other ways to install: %s\n\n' "$readme" >&2
  exit 1
}

# step LABEL COMMAND...: runs COMMAND with its output in the log. On a
# terminal a spinner and the elapsed time stand in for that output;
# --verbose shows it as it comes.
step() {
  label=$1
  shift
  # refreshes sudo's timestamp, so it never asks behind the spinner
  if [ "$sudo" = sudo ]; then sudo -v; fi
  if [ -n "$verbose" ]; then
    info "$label"
    { "$@" 2>&1 && echo 0 > "$tmp/rc" || echo $? > "$tmp/rc"; } | tee -a "$log"
    [ "$(cat "$tmp/rc")" = 0 ] || fail "$label failed"
    return
  fi
  # doas has no -v: the spinner only when it won't ask again (persist, nopass)
  if [ -z "$tty" ] || { [ "$sudo" = doas ] && ! doas -n true 2>/dev/null; }; then
    info "$label"
    "$@" >> "$log" 2>&1 || fail "$label failed"
    return
  fi
  "$@" >> "$log" 2>&1 &
  pid=$!
  start=$(date +%s)
  printf '\033[?25l'
  while kill -0 "$pid" 2>/dev/null; do
    for frame in $frames; do
      kill -0 "$pid" 2>/dev/null || break
      elapsed=$(($(date +%s) - start))
      printf '\r  %b%s%b %s… %b%d:%02d%b ' "$frost" "$frame" "$reset" "$label" "$dim" \
        $((elapsed / 60)) $((elapsed % 60)) "$reset"
      sleep 0.1 2>/dev/null || sleep 1
    done
  done
  printf '\r\033[K\033[?25h'
  wait "$pid" || fail "$label failed"
}

cleanup() {
  [ -z "${tty:-}" ] || printf '\033[?25h'
  rm -rf "${tmp:-}"
}

outro() {
  printf '\n  %b▀█▀ █▀█ █ █▀▄ █%b\n' "$frost" "$reset"
  printf '  %b █  █▀▄ █ █▄▀ █%b\n\n' "$frost" "$reset"
  if [ -z "$theme" ]; then
    printf '  %-26s %bthumbnails and default app on, once per user%b\n' "tridi theme auto" "$dim" "$reset"
  fi
  printf '  %-26s %bopen files together%b\n' "tridi scan.pcd part.step" "$dim" "$reset"
  printf '  %-26s %bthe keys, formats and options%b\n' "tridi --help" "$dim" "$reset"
  printf '\n  %bhttps://github.com/rccnroll/tridi%b\n\n' "$dim" "$reset"
}

# =========================================== System =============================================

detect() {
  [ "$(uname -s)" = Linux ] || fail "tridi is for Linux; this is $(uname -s)"
  [ "$(uname -m)" = x86_64 ] || fail "tridi is built for x86_64 only; this is $(uname -m)"
  [ -r /etc/os-release ] || fail "can't tell which Linux this is (no /etc/os-release)"
  # shellcheck disable=SC1091
  . /etc/os-release
  distro=${NAME:-${ID:-Linux}}
  family=
  case ${ID:-} in
    steamos) fail "SteamOS's system is read-only: there's no package to install there" ;;
  esac
  for id in ${ID:-} ${ID_LIKE:-}; do
    case $id in
      debian | ubuntu) family=apt ;;
      fedora) family=dnf ;;
      arch) family=pacman ;;
      nixos) family=nix ;;
    esac
    [ -z "$family" ] || break
  done
  # Fedora Atomic (Silverblue, Kinoite, Bazzite...): the .rpm is layered on
  # the system image
  if [ -e /run/ostree-booted ]; then
    [ "$family" = dnf ] || fail "$distro is image-based (ostree), and tridi only has a package for Fedora's"
    family=ostree
  fi
  if [ -z "$family" ]; then
    printf '  %b%s%b No tridi package for %s yet.\n' "$red" "$cross" "$reset" "$distro" >&2
    printf '    To ask for one, open an issue at %s with:\n' "$issues" >&2
    printf '    ID=%s ID_LIKE=%s VERSION_ID=%s\n    %s\n' "${ID:-}" "${ID_LIKE:-}" "${VERSION_ID:-}" "$(uname -srm)" >&2
    printf '  other ways to install: %s\n\n' "$readme" >&2
    exit 1
  fi
  # the .deb is built on Debian 12: Ubuntu 22.04 and its derivatives (Mint
  # 21, Pop!_OS 22.04) are older; turned away before anything is written
  if [ "$family" = apt ] && [ -z "$uninstall" ]; then
    glibc=$(getconf GNU_LIBC_VERSION | awk '{print $2}')
    if ! echo "$glibc" | awk -F. '{exit !($1 > 2 || ($1 == 2 && $2 >= 36))}'; then
      fail "$distro is too old for the .deb: it needs glibc 2.36 (Debian 12, Ubuntu 24.04), this has $glibc"
    fi
  fi
}

get_root() {
  if [ "$(id -u)" = 0 ]; then
    sudo=
  elif command -v sudo >/dev/null; then
    sudo=sudo
    if [ -n "$uninstall" ]; then
      info "sudo needs your password once, to remove tridi and its repository"
    else
      info "sudo needs your password once, to add tridi's repository and install it"
    fi
    sudo -v || fail "sudo didn't give root"
  elif command -v doas >/dev/null; then
    sudo=doas
    info "doas needs your password, to install or remove system packages"
    doas true || fail "doas didn't give root"
  else
    fail "this needs root: run it as root, or set up sudo or doas"
  fi
}

as_root() { $sudo "$@"; }

installed_version() {
  # "tridi 3.2.0"; without awk, which a minimal Nix doesn't have
  if command -v tridi >/dev/null 2>&1; then
    v=$(tridi --version 2>/dev/null) || return 0
    echo "${v#tridi }"
  fi
}

# fetch URL FILE: a failed or cut download stops the script before anything
# lands in /etc
fetch() {
  curl -fsSL --retry 3 "$1" -o "$2" || {
    echo "cannot download $1"
    return 1
  }
}

# as the user who ran the script, also when that was through sudo
set_theme() {
  [ -n "$theme" ] || return 0
  if [ "$(id -u)" = 0 ] && [ -n "${SUDO_USER:-}" ]; then
    set -- sudo -u "$SUDO_USER" tridi theme "$theme"
  else
    set -- tridi theme "$theme"
  fi
  if "$@" >> "$log" 2>&1; then
    done_line "Theme set to $theme" "the viewer; thumbnails and default app on"
  else
    warn "tridi theme $theme didn't run; run it yourself once"
  fi
}

# ============================================= apt ==============================================

apt_repo() {
  updates="apt upgrade"
  # the same files the .deb installs, both conffiles
  printf 'Types: deb\nURIs: %s/apt/\nSuites: ./\nSigned-By: /etc/apt/keyrings/tridi.asc\n' "$repo" > "$tmp/tridi.sources"
  as_root install -D -m 644 "$tmp/tridi.asc" /etc/apt/keyrings/tridi.asc
  as_root install -m 644 "$tmp/tridi.sources" /etc/apt/sources.list.d/tridi.sources
}

apt_install() {
  # update refreshes the package lists; it upgrades nothing
  as_root apt-get update &&
    # keep the files just written over the package's, if they differ
    as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y \
      -o Dpkg::Options::=--force-confold tridi
}

apt_uninstall() {
  if dpkg -s tridi >/dev/null 2>&1; then
    step "Removing tridi" as_root env DEBIAN_FRONTEND=noninteractive apt-get purge -y tridi
  fi
  as_root rm -f /etc/apt/sources.list.d/tridi.sources /etc/apt/keyrings/tridi.asc
}

# ============================================= dnf ==============================================

# dnf_repo [KEY]: the same file the .rpm installs (packaging/repo/tridi.repo),
# with the key at KEY, by default on $repo
dnf_repo() {
  updates="dnf upgrade"
  printf '[tridi]\nname=tridi\nbaseurl=%s/rpm\nenabled=1\ngpgcheck=1\nrepo_gpgcheck=1\ngpgkey=%s\n' \
    "$repo" "${1:-$repo/tridi.asc}" > "$tmp/tridi.repo"
  as_root install -m 644 "$tmp/tridi.repo" /etc/yum.repos.d/tridi.repo
}

dnf_install() {
  as_root dnf install -y tridi
}

dnf_uninstall() {
  if rpm -q tridi >/dev/null 2>&1; then
    step "Removing tridi" as_root dnf remove -y tridi
  fi
  as_root rm -f /etc/yum.repos.d/tridi.repo /etc/yum.repos.d/tridi.repo.rpmnew /etc/yum.repos.d/tridi.repo.rpmsave
  for key in $(rpm -q gpg-pubkey --qf '%{NAME}-%{VERSION}-%{RELEASE} %{SUMMARY}\n' | awk '/tridi packages/ {print $1}'); do
    as_root rpm -e "$key"
  done
}

# ===================================== rpm-ostree (Fedora Atomic) ===============================

# tridi is layered on the system image: it is there after a reboot, and
# updates with the system (rpm-ostree upgrade, or the automatic updates)
ostree_main() {
  if [ -n "$uninstall" ]; then
    step "Removing tridi from the system image" as_root rpm-ostree uninstall -y --idempotent tridi
    as_root rm -f /etc/yum.repos.d/tridi.repo /etc/yum.repos.d/tridi.repo.rpmnew \
      /etc/yum.repos.d/tridi.repo.rpmsave /etc/pki/rpm-gpg/tridi.asc
    done_line "tridi and its repository removed" "gone after a reboot"
    printf '\n'
    return
  fi
  old=$(installed_version)
  step "Downloading tridi's key" fetch "$repo/tridi.asc" "$tmp/tridi.asc"
  # rpm-ostree doesn't download a key to check the repository's signature
  as_root install -D -m 644 "$tmp/tridi.asc" /etc/pki/rpm-gpg/tridi.asc
  dnf_repo file:///etc/pki/rpm-gpg/tridi.asc
  updates="rpm-ostree upgrade"
  done_line "Repository added" "${repo#https://}"
  step "Adding tridi to the system image" as_root rpm-ostree install -y --idempotent tridi
  if [ -n "$old" ]; then
    done_line "tridi $old is installed" "updates come with $updates"
    set_theme
  else
    done_line "tridi added to the system image" "reboot to start it"
    [ -z "$theme" ] || info "after the reboot: tridi theme $theme"
  fi
  outro
}

# ============================================ pacman ============================================

pacman_repo() {
  updates="pacman -Syu"
  as_root pacman-key --add "$tmp/tridi.asc" >> "$log" 2>&1 || fail "pacman-key --add failed"
  # trusted as much as this script: both come from $repo over https
  fpr=$(gpg --homedir "$tmp" --with-colons --show-keys "$tmp/tridi.asc" 2>/dev/null | awk -F: '/^fpr/ {print $10; exit}')
  as_root pacman-key --lsign-key "$fpr" >> "$log" 2>&1 || fail "pacman-key --lsign-key failed"
  if ! grep -q '^\[tridi\]' /etc/pacman.conf; then
    printf '\n[tridi]\nServer = %s/arch\n' "$repo" | as_root tee -a /etc/pacman.conf >/dev/null
  fi
}

pacman_install() {
  # tridi alone, as `pacman -S` does, without -Syu: a config naming only
  # [tridi] refreshes tridi's database and leaves Arch's alone (refreshing
  # those without upgrading would be a partial upgrade)
  printf '[options]\nArchitecture = auto\nSigLevel = Required DatabaseOptional\n[tridi]\nServer = %s/arch\n' "$repo" > "$tmp/pacman.conf"
  as_root pacman -Sy --config "$tmp/pacman.conf" --noconfirm || return 1
  as_root pacman -S --needed --noconfirm tridi || {
    echo "if a dependency failed to download, the system's lists are old: sudo pacman -Syu tridi"
    return 1
  }
}

pacman_uninstall() {
  if pacman -Q tridi >/dev/null 2>&1; then
    step "Removing tridi" as_root pacman -Rns --noconfirm tridi
  fi
  as_root sed -i '/^\[tridi\]$/,/^Server = .*\/arch$/d' /etc/pacman.conf
  as_root rm -f /var/lib/pacman/sync/tridi.db /var/lib/pacman/sync/tridi.db.sig \
    /var/lib/pacman/sync/tridi.files /var/lib/pacman/sync/tridi.files.sig
  as_root pacman-key --delete 8678DB8B6DDD99C803179BCFF978939D2E186155 >> "$log" 2>&1 || true
}

# ============================================= Nix ==============================================

nix_main() {
  updates="nix profile upgrade tridi"
  if [ -n "$uninstall" ]; then
    step "Removing tridi" nixx profile remove tridi
    done_line "tridi removed"
    printf '\n'
    return
  fi
  PATH="$HOME/.nix-profile/bin:$PATH"
  old=$(installed_version)
  if nixx profile list --json 2>/dev/null | grep -q '"tridi":'; then
    step "Updating tridi $old" nixx profile upgrade tridi
  else
    step "Building tridi from its flake" nixx profile install github:rccnroll/tridi
  fi
  new=$(installed_version)
  [ -n "$new" ] || fail "tridi didn't install"
  done_line "tridi $new installed" "for this user; updates come with $updates"
  info "for every user instead, in a flake-based configuration.nix:"
  printf '    %binputs.tridi.url = "github:rccnroll/tridi";%b\n' "$dim" "$reset"
  printf '    %benvironment.systemPackages = [ inputs.tridi.packages.x86_64-linux.default ];%b\n' "$dim" "$reset"
  set_theme
  outro
}

nixx() { nix --extra-experimental-features "nix-command flakes" "$@"; }

main "$@"
