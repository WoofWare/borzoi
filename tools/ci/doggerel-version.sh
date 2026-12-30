#!/usr/bin/env bash
# Checks that a version of the NuGet package `WoofWare.Doggerel` can be released:
# that we can write its number correctly everywhere, and that it hasn't been
# released already.
#
# Usage: doggerel-version.sh VERSION
set -euo pipefail

version="${1?usage: doggerel-version.sh VERSION}"

# NuGet changes some versions, for example by removing leading zeros, and the
# action that publishes the package misreads a suffix that contains a dot. We
# only allow versions that both of them leave as they are.
number='(0|[1-9][0-9]*)'
if ! [[ "$version" =~ ^$number\.$number\.$number(-[a-z][a-z0-9]*)?$ ]]; then
  echo "error: '$version' isn't a version like 0.1.0 or 0.1.0-beta1" >&2
  exit 1
fi

# The action that publishes the package succeeds without doing anything if the
# version is already on nuget.org.
answer="$(mktemp)"
trap 'rm -f "$answer"' EXIT
status="$(curl --silent --show-error --retry 3 --output "$answer" --write-out '%{http_code}' \
  https://api.nuget.org/v3-flatcontainer/woofware.doggerel/index.json)"
case "$status" in
  # There is no version of the package yet.
  404) ;;
  200)
    if jq --exit-status --arg version "$version" '.versions | index($version)' "$answer" >/dev/null; then
      echo "error: $version is already on nuget.org" >&2
      exit 1
    fi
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
