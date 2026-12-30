#!/usr/bin/env bash
# Creates the tag for a version of the NuGet package `WoofWare.Doggerel`. If the
# tag exists already, checks that it is on our commit. It never moves a tag.
#
# Usage: doggerel-tag.sh VERSION COMMIT
#
# `gh` needs GH_TOKEN and GH_REPO.
set -euo pipefail

usage='usage: doggerel-tag.sh VERSION COMMIT'
version="${1?$usage}"
commit="${2?$usage}"
tag="WoofWare.Doggerel.$version"

if gh api "repos/$GH_REPO/git/refs" -f "ref=refs/tags/$tag" -f "sha=$commit" >/dev/null; then
  echo "created the tag $tag on $commit"
  exit 0
fi

if ! tagged="$(gh api "repos/$GH_REPO/git/ref/tags/$tag" --jq .object.sha)"; then
  echo "error: GitHub refused to create the tag $tag. It does that if a file in" \
    ".github/workflows has changed on main since this run started. Nothing has been" \
    "published, so start a new run" >&2
  exit 1
fi
if [[ "$tagged" != "$commit" ]]; then
  echo "error: the tag $tag is on $tagged, not on $commit" >&2
  exit 1
fi
echo "the tag $tag is already on $commit"
