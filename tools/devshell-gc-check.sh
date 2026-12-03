#!/usr/bin/env bash
# Asserts that a garbage collection run now would delete nothing a live
# `nix develop` shell of this checkout's flake depends on: no path in the
# closure of the shell's environment (NIX_GCROOT) is dead. The devshell's
# shellHook holds that environment open so the collector sees it as a root
# (see `flake.nix`).
#
# `nix-store --gc --print-dead` is a dry run: it lists, and deletes nothing.
#
#   bash tools/devshell-gc-check.sh
#
# It always enters a fresh `nix develop` of the checkout it lives in, so a
# shell inherited from elsewhere (another worktree, an older revision) is
# never the one checked.
set -euo pipefail

if [ "${1-}" != --inside-devshell ]; then
  repo=$(cd "$(dirname "$0")/.." && pwd)
  exec nix develop "$repo" --command bash "$repo/tools/devshell-gc-check.sh" --inside-devshell
fi
: "${NIX_GCROOT:?devshell-gc-check: nix develop set no NIX_GCROOT}"

closure=$(nix-store --query --requisites "$NIX_GCROOT" | sort)
dead=$(nix-store --gc --print-dead | sort)
live_but_dead=$(comm -12 <(printf '%s\n' "$closure") <(printf '%s\n' "$dead"))

if [ -n "$live_but_dead" ]; then
  echo "devshell-gc-check: a garbage collection now would delete these paths of this shell ($NIX_GCROOT):" >&2
  printf '%s\n' "$live_but_dead" >&2
  exit 1
fi
echo "devshell-gc-check: all $(printf '%s\n' "$closure" | wc -l | tr -d ' ') paths of $NIX_GCROOT are live"
