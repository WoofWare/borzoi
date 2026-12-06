#!/usr/bin/env bash
# Lay a baseline recorder into a checkout of another revision, and print the
# `cargo test -p borzoi-msbuild` arguments that run its `record_baseline`.
#
# Usage: bash tools/msbuild-recorder-target.sh <checkout> <recorder.rs>
#
# `tools/path-fixup-baseline.sh` and `tools/rejection-baseline.sh` run their
# recorder at a pinned revision, which may be older than the one integration
# binary `crates/msbuild/tests/all`. The recorder is written as a group of
# that binary (`use crate::common;`). At a revision that has the binary it
# joins it as one more group; at one whose tests are a target per file beside
# `tests/common`, it becomes a target of its own that declares `mod common;`.
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <checkout> <recorder.rs>" >&2
  exit 2
fi
tests="$1/crates/msbuild/tests"
recorder=$2
name=$(basename "$recorder" .rs)
grep -qx 'use crate::common;' "$recorder" || {
  echo "$recorder does not reach the test helpers as \`use crate::common;\`" >&2
  exit 1
}

if [ -f "$tests/all/main.rs" ]; then
  cp "$recorder" "$tests/all/$name.rs"
  grep -qx "mod $name;" "$tests/all/main.rs" || echo "mod $name;" >>"$tests/all/main.rs"
  echo "--test all -- --ignored --exact $name::record_baseline"
elif [ -f "$tests/common/mod.rs" ]; then
  sed 's/^use crate::common;$/mod common;/' "$recorder" >"$tests/$name.rs"
  echo "--test $name -- --ignored --exact record_baseline"
else
  echo "$1 has neither crates/msbuild/tests/all/main.rs nor crates/msbuild/tests/common/mod.rs" >&2
  exit 1
fi
