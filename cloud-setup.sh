#!/usr/bin/env bash
# Setup script for a Claude Code cloud environment that builds borzoi.
#
# Paste it into the environment's "Setup script" box. It puts the whole of
# borzoi's dev shell (the Rust toolchain, the .NET SDKs, the vendored crates,
# the NuGet closure, the F# compiler source) in /nix/store, so that a session's
# first `nix develop` has nothing to download or build.
#
# The environment has to allow two hosts besides the default package-manager
# list:
#   globalcdn.nuget.org           www.nuget.org redirects package downloads there
#   builds.dotnet.microsoft.com   the packages nix/hostfxr-grading.nix pins
#
# It always exits 0, because a setup script that fails can stop the session
# from starting, and a session with a cold store is only slower. What it did is
# in /var/log/borzoi-setup.log, whose last line says "ready" or "NOT ready".
#
# `nix` on a later session's PATH: the base image installs Nix and puts it on
# the PATH of every shell (/etc/profile.d/nix.sh, /etc/bash.bashrc), so there is
# nothing to do. Where this script has to install Nix itself, it links the
# commands into /usr/local/bin.
set -uo pipefail

flake=github:WoofWare/borzoi
nix_installer=https://releases.nixos.org/nix/nix-2.36.1/install
log=/var/log/borzoi-setup.log
# Seconds the whole script may take. The environment is only cached if the
# script ends within about five minutes.
budget=270

export HOME=${HOME:-/root}
exec > >(tee -a "$log") 2>&1
say() { printf '[borzoi-setup +%ss] %s\n' "$SECONDS" "$*"; }

finish() {
  say "$1; $(du -sm /nix/store 2>/dev/null | cut -f1) MB in /nix/store, $(df -BM --output=avail / | tail -1 | tr -d ' ') free"
  exit 0
}

# The profile script reads variables that may be unset.
load_nix() {
  local profile
  for profile in /nix/var/nix/profiles/default/etc/profile.d/nix-daemon.sh "$HOME/.nix-profile/etc/profile.d/nix.sh"; do
    if ! command -v nix >/dev/null && [ -e "$profile" ]; then
      set +u
      # shellcheck disable=SC1090
      . "$profile"
      set -u
    fi
  done
  command -v nix >/dev/null
}

if ! load_nix; then
  say "no Nix in the image; installing $nix_installer"
  mkdir -p /etc/nix
  if [ ! -e /etc/nix/nix.conf ]; then
    printf '%s\n' 'build-users-group =' 'sandbox = false' >/etc/nix/nix.conf
  fi
  installer=$(mktemp)
  curl -fsSL --retry 3 "$nix_installer" -o "$installer" && sh "$installer" --no-daemon --yes
  rm -f "$installer"
  load_nix || finish "NOT ready: Nix is not installed"
  ln -sf "$HOME"/.nix-profile/bin/nix* /usr/local/bin/
fi
say "$(nix --version) at $(command -v nix)"

# Entering the shell also runs its shellHook, which writes the vendored cargo
# registry's config and the NuGet package directory under ~/.cache/borzoi.
# --profile makes the shell a garbage-collection root, so a session that runs
# short of disk can run `nix-collect-garbage` without losing it.
timeout --kill-after=10 "$((budget - SECONDS))" \
  nix --extra-experimental-features 'nix-command flakes' \
  develop --profile /nix/var/nix/profiles/borzoi-devshell "$flake" --command true
status=$?
if [ "$status" -eq 0 ]; then
  finish "ready"
else
  # What finished downloading or building is kept, so a session's own
  # `nix develop` carries on from here.
  finish "NOT ready: nix develop exited $status"
fi
