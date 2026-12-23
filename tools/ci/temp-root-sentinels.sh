#!/usr/bin/env bash
# Fails, naming the package, unless the library unit tests of
# `borzoi-oracle-harness` and of every workspace package that depends on it run
# the sentinel `temp_root_holds_no_searched_file`
# (`crates/oracle-harness/src/temp_root.rs` says what it is for).
#
# Each package's sentinel is run, not looked for in its source: a commented
# out, `cfg`d out or `#[ignore]`d test reads much like one that runs.
#
# Run it outside `nix develop`: each command enters the devshell itself.
set -euo pipefail
unset CDPATH
cd "$(dirname "$0")/../.."

harness=borzoi-oracle-harness
sentinel=temp_root_holds_no_searched_file

metadata="$(nix develop --command cargo metadata --no-deps --format-version 1)"
# A dependency's `name` is the package's own, whatever the manifest renames it to.
users="$(jq --arg harness "$harness" '
  [.packages[]
   | select(.name == $harness or any(.dependencies[]; .name == $harness))]' <<<"$metadata")"
packages="$(jq -r '.[].name' <<<"$users")"

# The harness always lists itself, so more than one line means that the
# dependents were read.
if [[ "$(wc -l <<<"$packages")" -lt 2 ]]; then
  echo "temp-root-sentinels.sh: found no package that depends on $harness" >&2
  exit 1
fi

# `--lib` below runs a library's tests even under `[lib] test = false`, which
# leaves them out of an unfiltered `cargo test -p`, so the flag is read here.
untested="$(jq -r '
  .[]
  | select(any(.targets[]; .test and any(.kind[]; test("lib$|^proc-macro$"))) | not)
  | .name' <<<"$users")"
if [[ -n "$untested" ]]; then
  echo "temp-root-sentinels.sh: cargo test runs no library unit tests in:" "$untested" >&2
  exit 1
fi

# Cargo's output goes to a file, not into `$(...)`: building `borzoi` leaves a
# C# compiler server running for ten idle minutes, and `$(...)` waits until
# every process that inherited its pipe has gone.
log="$(mktemp)"
trap 'rm -f "$log"' EXIT

missing=()
while IFS= read -r package; do
  echo "=== $package ==="
  # A package's features are the ones `cargo test -p` gives it, so one build
  # per package.
  nix develop --command cargo test -p "$package" --lib -- --exact "$sentinel" \
    </dev/null >"$log" || {
    cat "$log"
    echo "temp-root-sentinels.sh: $package's run of $sentinel failed" >&2
    exit 1
  }
  cat "$log"
  grep -q '^test result: ok\. 1 passed;' "$log" || missing+=("$package")
done <<<"$packages"

if [[ ${#missing[@]} -gt 0 ]]; then
  echo "temp-root-sentinels.sh: no $sentinel ran in: ${missing[*]}" >&2
  echo "Add the test to the package's src/lib.rs, as crates/cst/src/lib.rs has it." >&2
  exit 1
fi
