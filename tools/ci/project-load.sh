#!/usr/bin/env bash
# Which ordinary projects the server loads, and what stops the rest: the
# projects `nix/project-load-corpus.json` pins, against each dotnet root the
# devshell holds, pinned in `crates/lsp/tests/manifests/project_load.txt`.
#
#   bash tools/ci/project-load.sh
#   BORZOI_UPDATE_MANIFESTS=1 bash tools/ci/project-load.sh
#
# The whole-project gate (`project-corpus-gate.sh`) asks whether the answers
# are right, over library projects it can compare with FCS. This asks only
# whether a project loads at all, so it takes the test projects, whose
# packages bring in most of the MSBuild code that has stopped one.
#
# Each run checks the projects out afresh, in a directory of its own that it
# deletes, so runs share nothing but the packages folder, which NuGet itself
# locks. CI runs it as `project-corpus-gate.sh project-load`. Run it outside
# `nix develop`: it enters the devshell itself.
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$repo"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# The real path: `dotnet restore` loses the references of a project under a
# link, and macOS's temporary directory is one.
real="$(cd "$work" && pwd -P)"
packages="${XDG_CACHE_HOME:-$HOME/.cache}/borzoi/project-load-packages"
mkdir -p "$packages"

RUNNER_TEMP="$real" GITHUB_WORKSPACE="$repo" GITHUB_ENV="$real/env" \
  BORZOI_CORPUS_PINS=nix/project-load-corpus.json BORZOI_CORPUS_PACKAGES="$packages" \
  bash tools/ci/project-corpus.sh

# Read as data, not sourced: the values are paths.
value() { # name
  sed -n "s/^$1=//p" "$real/env"
}
list="$(value BORZOI_PROJECT_LIST)"
pinned="$(value BORZOI_PROJECT_PINNED)"
[ -n "$list" ] && [ -n "$pinned" ] || { echo "project-load: no projects were materialised" >&2; exit 1; }

nix develop --command env \
  BORZOI_PROJECT_LOAD_LIST="$list" \
  BORZOI_PROJECT_LOAD_PINNED="$pinned" \
  BORZOI_PROJECT_LOAD_PACKAGES="$packages" \
  BORZOI_PROJECT_LOAD_CHECKOUTS="$real/project-corpus" \
  cargo test -p borzoi --test all project_load::pinned_projects -- --ignored --nocapture
