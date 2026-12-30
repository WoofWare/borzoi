#!/usr/bin/env bash
# Checks that a version of the NuGet package `WoofWare.Doggerel` can be released:
# that we can write its number correctly everywhere, and that it hasn't been
# released already.
#
# Usage: doggerel-version.sh VERSION
set -euo pipefail

version="${1?usage: doggerel-version.sh VERSION}"

# NuGet changes how some versions are written, for example by removing leading
# zeros or by ignoring case. We only allow versions that it leaves as they are.
# It refuses a number that doesn't fit in 32 bits, so we allow up to 9 digits.
number='(0|[1-9][0-9]{0,8})'
if ! [[ "$version" =~ ^$number\.$number\.$number(-[a-z][a-z0-9]*(\.$number)?)?$ ]]; then
  echo "error: '$version' isn't a version like 0.1.0 or 0.1.0-beta.1" >&2
  exit 1
fi

# Publishing a version that already exists does nothing, so we have to notice it
# here.
answer="$(mktemp)"
trap 'rm -f "$answer"' EXIT
status="$(curl --silent --show-error --retry 3 --output "$answer" --write-out '%{http_code}' \
  https://api.nuget.org/v3-flatcontainer/woofware.doggerel/index.json)"
case "$status" in
  # There is no version of the package yet.
  404) ;;
  200)
    exists="$(jq --arg version "$version" '
      if (.versions | type) == "array" then any(.versions[]; . == $version)
      else error("this is not a list of versions") end' "$answer")"
    case "$exists" in
      false) ;;
      true)
        echo "error: $version is already on nuget.org" >&2
        exit 1
        ;;
      *)
        echo "error: nuget.org did not answer with a list of versions" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "error: nuget.org answered with HTTP status $status" >&2
    exit 1
    ;;
esac

tag="WoofWare.Doggerel.$version"
found="$(git ls-remote origin "refs/tags/$tag")"
if [[ -n "$found" ]]; then
  echo "error: the tag $tag already exists" >&2
  exit 1
fi

echo "$version can be released"
