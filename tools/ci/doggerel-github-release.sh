#!/usr/bin/env bash
# Creates the GitHub release for a version of the NuGet package
# `WoofWare.Doggerel`, whose tag has to exist already (see `doggerel-tag.sh`). If
# the release exists already, checks that it has our package. It never changes or
# deletes a release.
#
# Usage: doggerel-github-release.sh VERSION PACKAGE COMMIT
#
# `gh` needs GH_TOKEN and GH_REPO.
set -euo pipefail

usage='usage: doggerel-github-release.sh VERSION PACKAGE COMMIT'
version="${1?$usage}"
package="${2?$usage}"
commit="${3?$usage}"
tag="WoofWare.Doggerel.$version"

tagged="$(gh api "repos/$GH_REPO/git/ref/tags/$tag" --jq .object.sha)"
if [[ "$tagged" != "$commit" ]]; then
  echo "error: the tag $tag is on $tagged, not on $commit" >&2
  exit 1
fi

# If this fails for any reason except that there is no release, then creating
# one fails too, because it already exists.
is_draft="$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null || true)"
if [[ "$is_draft" == true ]]; then
  # An interrupted attempt may have left it, but it may also be somebody's work.
  echo "error: there is a draft release for $tag. Delete it, then run this again" >&2
  exit 1
fi
if [[ "$is_draft" != false ]]; then
  prerelease=false
  if [[ "$version" == *-* ]]; then prerelease=true; fi
  gh release create "$tag" "$package" --verify-tag --title "$tag" \
    --notes "https://www.nuget.org/packages/WoofWare.Doggerel/$version" \
    --prerelease="$prerelease"
fi

downloaded="$(mktemp -d)"
trap 'rm -rf "$downloaded"' EXIT
gh release download "$tag" --pattern "$tag.nupkg" --dir "$downloaded"
if ! cmp "$downloaded/$tag.nupkg" "$package"; then
  echo "error: the GitHub release $tag has a different package" >&2
  exit 1
fi
echo "the GitHub release $tag has our package, and its tag is on $commit"
