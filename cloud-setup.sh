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
# It uses the Nix that the base image ships, linked at /usr/local/bin/nix, so
# every shell of a later session finds `nix` with nothing more to do. It does
# not install Nix: the official installer fails in this image, whose `tar`
# saves links that leave the unpacked folder as plain files, which breaks the
# libraries in Nix's tarball.
set -uo pipefail

flake=github:WoofWare/borzoi
log=/var/log/borzoi-setup.log
# Seconds `nix develop` may take. The environment is only cached if the script
# ends within about five minutes.
budget=270

export HOME=${HOME:-/root}
export PATH=$PATH:/nix/var/nix/profiles/default/bin
say() { printf '[borzoi-setup +%ss] %s\n' "$SECONDS" "$*"; }

setup() {
  if ! command -v nix >/dev/null; then
    say "NOT ready: this image has no Nix"
    return
  fi
  say "$(nix --version) at $(command -v nix)"
  # Entering the shell also runs its shellHook, which writes the vendored cargo
  # registry's config and the NuGet package directory under ~/.cache/borzoi.
  # --profile makes the shell a garbage-collection root, so a session that runs
  # short of disk can collect garbage without losing it.
  local status=0 size
  timeout --kill-after=10 "$budget" \
    nix develop --profile /nix/var/nix/profiles/borzoi-devshell "$flake" --command true || status=$?
  size="$(du -sm /nix/store | cut -f1) MB in /nix/store"
  # What finished downloading or building is kept either way, so after a
  # failure a session's own `nix develop` carries on from there.
  if [ "$status" -eq 0 ]; then say "ready; $size"; else say "NOT ready: nix develop exited $status; $size"; fi
}

setup 2>&1 | tee -a "$log"
exit 0
