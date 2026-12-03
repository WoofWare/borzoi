#!/usr/bin/env bash
# Asserts that a garbage collection run now would delete nothing a live
# `nix develop` shell of this flake depends on: no path in the closure of the
# shell's environment (NIX_GCROOT) is dead. The devshell's shellHook holds
# that environment open so the collector sees it as a root (see `flake.nix`).
#
# `nix-store --gc --print-dead` is a dry run: it lists, and deletes nothing.
#
# Run it from the repo root, outside the devshell (it enters one itself):
#   bash tools/devshell-gc-check.sh
set -euo pipefail

if [ -z "${NIX_GCROOT-}" ]; then
  exec nix develop --command bash "$0" "$@"
fi

closure=$(nix-store --query --requisites "$NIX_GCROOT" | sort)
dead=$(nix-store --gc --print-dead 2>/dev/null | sort)
live_but_dead=$(comm -12 <(printf '%s\n' "$closure") <(printf '%s\n' "$dead"))

if [ -n "$live_but_dead" ]; then
  echo "devshell-gc-check: a garbage collection now would delete these paths of this shell ($NIX_GCROOT):" >&2
  printf '%s\n' "$live_but_dead" >&2
  exit 1
fi
echo "devshell-gc-check: all $(printf '%s\n' "$closure" | wc -l | tr -d ' ') paths of $NIX_GCROOT are live"
