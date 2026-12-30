#!/usr/bin/env bash
# Creates the GitHub release for a version of the NuGet package
# `WoofWare.Doggerel`, or finishes one that an earlier attempt started. Then
# checks that the release has our package and that its tag is on our commit.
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

# If this fails for any reason except that there is no release, then creating
# one fails too, because it already exists.
is_draft="$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null || true)"

# `gh` makes a draft, uploads the package to it, and then publishes it. A draft
# means that an earlier attempt was interrupted.
if [[ "$is_draft" == true ]]; then
  gh release delete "$tag" --yes
fi
if [[ "$is_draft" != false ]]; then
  prerelease=false
  if [[ "$version" == *-* ]]; then prerelease=true; fi
  gh release create "$tag" "$package" --target "$commit" --title "$tag" \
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
tagged="$(gh api "repos/$GH_REPO/git/ref/tags/$tag" --jq .object.sha)"
if [[ "$tagged" != "$commit" ]]; then
  echo "error: the tag $tag is on $tagged, not on $commit" >&2
  exit 1
fi
echo "the GitHub release $tag has our package, and its tag is on $commit"
