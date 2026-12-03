#!/usr/bin/env bash
# Asserts that a garbage collection run now would delete nothing a live
# `nix develop` shell of this checkout's flake depends on: no path in the
# closure of the shell's environment (NIX_GCROOT) is dead. The devshell's
# shellHook holds that environment open so the collector sees it as a root
# (see `flake.nix`).
#
# `nix-store --gc --print-live` is a dry run: it lists, and deletes nothing.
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

# The root must be this shell's own descriptor, inherited by the command
# `nix develop` execs (this process). Liveness alone could come from another
# root of the same environment, such as a nix-direnv profile.
# (macOS's /dev/fd reports devfs's device, not the file's, so `test -ef`
# cannot compare through it; ask for the paths instead.)
open_paths() {
  if [ -d /proc/$$/fd ]; then
    for fd in /proc/$$/fd/*; do readlink "$fd" || true; done
  else
    lsof -a -p $$ -Fn | sed -n 's/^n//p'
  fi
}
paths=$(open_paths)
if ! grep -Fx -- "$NIX_GCROOT" <<<"$paths" >/dev/null; then
  echo "devshell-gc-check: this devshell command holds no descriptor on its environment ($NIX_GCROOT)" >&2
  exit 1
fi

closure=$(nix-store --query --requisites "$NIX_GCROOT" | sort)
live=$(nix-store --gc --print-live | sort)
# Every member of the closure must be live. A member that is absent from the
# live set is either dead or already gone from the store; both fail.
not_live=$(comm -23 <(printf '%s\n' "$closure") <(printf '%s\n' "$live"))

if [ -n "$not_live" ]; then
  echo "devshell-gc-check: these paths of this shell ($NIX_GCROOT) are not live; a garbage collection now would delete them:" >&2
  printf '%s\n' "$not_live" >&2
  exit 1
fi
echo "devshell-gc-check: all $(printf '%s\n' "$closure" | wc -l | tr -d ' ') paths of $NIX_GCROOT are live"
