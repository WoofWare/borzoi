#!/usr/bin/env bash
# Usage: tools/hostfxr-audited-versions.sh <dotnet/runtime clone> [<audited tag>]
#
# The hostfxr versions SDK discovery's cross-check asks
# (`crates/lsp/src/sdk_host/audited_hostfxr.txt`): every release tag v10.0.N,
# up to the audited one (default v10.0.12), at which every file the input
# audit of `crates/lsp/src/sdk_host/answers.rs` cites has the same blob as at
# the audited tag. It prints those versions, one per line, and names on
# stderr each file that differs at another tag. Only trees are fetched.
#
# The clone needs nothing checked out:
#   git init <dir> && git -C <dir> remote add origin https://github.com/dotnet/runtime.git
#
# A version outside the list is one whose resolution path was not read, so
# widening the list is a new audit of the files below, not a rerun of this
# script with a later tag.
set -euo pipefail
R=$1
audited=${2:-v10.0.12}
files=(
  fxr/hostfxr.cpp
  fxr/sdk_resolver.cpp
  fxr/sdk_resolver.h
  fxr/sdk_info.cpp
  fxr/sdk_info.h
  fxr/fx_ver.cpp
  fxr/fx_ver.h
  fxr_resolver.cpp
  hostmisc/pal.unix.cpp
  hostmisc/pal.h
  hostmisc/utils.cpp
  hostmisc/utils.h
  hostmisc/trace.cpp
  json_parser.cpp
  json_parser.h
)
last=${audited##*.}
for n in $(seq 0 "$last"); do
  git -C "$R" fetch -q --depth 1 --filter=blob:none origin "refs/tags/v10.0.$n:refs/tags/v10.0.$n"
done
for n in $(seq 0 "$last"); do
  tag=v10.0.$n
  same=1
  for f in "${files[@]}"; do
    a=$(git -C "$R" rev-parse "$tag^{commit}:src/native/corehost/$f")
    b=$(git -C "$R" rev-parse "$audited^{commit}:src/native/corehost/$f")
    if [[ "$a" != "$b" ]]; then
      same=0
      echo "# $tag differs in $f" >&2
    fi
  done
  if [[ $same == 1 ]]; then echo "10.0.$n"; fi
done
