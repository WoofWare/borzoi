#!/usr/bin/env bash
# Compare borzoi with F# on the 25 projects of projects.tsv. A study, not a gate.
#
#   study/compare.sh setup ROOT           clone each project at its pin, edit it, build it
#   study/compare.sh run ROOT [NAME...]   compare (all, or those named), about 20 s each
#   study/compare.sh table ROOT           the figures of the last run
#
# Run it from the repository root, inside `nix develop`, after
#   cargo build --profile gate -p borzoi-corpus-diff --features surface-reference
#   dotnet build -c Release tools/fcs-dump
# `setup` builds other people's projects, which runs their build code, and needs
# github.com and nuget.org. Results go to ROOT/out/NAME: `manifest.txt` lists every
# name that isn't a plain match, `stderr.txt` holds the report.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; repo="$(dirname "$here")"
command="${1:?setup, run or table}"; root="$(mkdir -p "$2" && cd "$2" && pwd)"; shift 2
mkdir -p "$root/src" "$root/out" "$root/pkgs" "$root/home"

# The devshell pins NuGet offline; these projects need nuget.org.
theirs() { env HOME="$root/home" NUGET_PACKAGES="$root/pkgs" RestoreSources=https://api.nuget.org/v3/index.json "$@"; }

edit() { # what dir project
  case "$1" in
    -|in-dir) ;;
    no-artifacts) sed -i 's|<UseArtifactsOutput>true|<UseArtifactsOutput>false|' "$2/Directory.Build.props" ;; # borzoi reads only obj/ beside the project
    net10) sed -i 's/net11\.0/net10.0/' "$2/Directory.Build.props" ;; # the devshell's SDK is 10
    mathnet-package) # its C# project, as the package of the same sources
      sed -i 's|<ProjectReference Include="..\\Numerics\\Numerics.csproj" />|<PackageReference Include="MathNet.Numerics" Version="6.0.0-beta2" />|' "$2/$3" ;;
    deedle-utf8) # one Windows-1252 dash in a comment
      LC_ALL=C sed -i 's/\x97/ /g' "$2/src/Deedle/Vectors/VirtualVector.fs" ;;
    *) echo "unknown edit $1" >&2; exit 1 ;;
  esac
}

rows() { grep -v '^#' "$here/projects.tsv"; }
wanted() { [ $# -eq 1 ] && return 0; local n="$1"; shift; for w in "$@"; do [ "$w" = "$n" ] && return 0; done; return 1; }

case "$command" in
  setup)
    while IFS=$'\t' read -r name repository revision project symbols switches properties change <&3; do
      dir="$root/src/${repository/\//__}"
      if [ ! -d "$dir/.git" ]; then
        git init -q "$dir"; git -C "$dir" fetch -q --depth 1 "https://github.com/$repository" "$revision"
        git -C "$dir" checkout -q --detach FETCH_HEAD
        # Their global.json asks for an SDK that the devshell may lack.
        [ -f "$dir/global.json" ] && mv "$dir/global.json" "$dir/global.json.orig"
        edit "$change" "$dir" "$project"
      fi
      (cd "$dir"
       if [ -f paket.dependencies ]; then theirs dotnet tool restore; theirs dotnet paket restore; fi
       theirs dotnet build "$project" -c Debug -p:TreatWarningsAsErrors=false) > "$root/out/$name.build.log" 2>&1 \
        && echo "$name built" || echo "$name NOT BUILT, see $root/out/$name.build.log"
    done 3< <(rows) ;;
  run)
    export BORZOI_FCS_DUMP="$repo/tools/fcs-dump/bin/Release/net10.0/fcs-dump"
    while IFS=$'\t' read -r name repository _ project symbols switches properties change <&3; do
      wanted "$name" "$@" || continue
      dir="$root/src/${repository/\//__}"; out="$root/out/$name"; mkdir -p "$out"
      (
        export BORZOI_PROJECT_LIST="$dir/$project" BORZOI_STUDY_ROOT="$root/src" BORZOI_STUDY_DUMP="$out/manifest.txt"
        export BORZOI_PROJECT_REPORT_JSONL="$out/report.jsonl" BORZOI_STUDY_COMPARE_ONLY=1 BORZOI_STUDY_MEMBERS=1 FCS_STUDY_ALLOW_LINE=1
        [ "$switches" = - ] || export FCS_STUDY_SWITCHES="$switches"
        [ "$properties" = - ] || export BORZOI_PROJECT_MSBUILD_PROPERTIES="$properties"
        # `symbols`: the server refuses the project today over an #if symbol. ASIS=1 leaves it so.
        if [ "$symbols" = symbols ] && [ -z "${ASIS:-}" ]; then
          tfm="$("$repo/target/gate/borzoi-corpus-diff" 2>&1 >/dev/null | sed -n 's/^STUDY tfm Tfm("\([^"]*\)").*/\1/p' | head -n 1 || true)"
          BORZOI_STUDY_DEFINES="$(cd "$(dirname "$dir/$project")" && theirs dotnet msbuild "$(basename "$project")" ${tfm:+-p:TargetFramework=$tfm} \
            '-t:GenerateTargetFrameworkDefineConstants;AddImplicitDefineConstants' -getProperty:DefineConstants)"
          export BORZOI_STUDY_DEFINES
        fi
        [ "$change" = in-dir ] && cd "$(dirname "$dir/$project")" # its key file is named relative to there
        "$repo/target/gate/borzoi-corpus-diff" > /dev/null 2> "$out/stderr.txt" || true
      )
      echo "$name $(grep -E 'corpus-diff (matches|deferrals|divergences)|^skipped' "$out/stderr.txt" | cut -d' ' -f2-20 | tr '\n' ' ' | cut -c1-260)"
    done 3< <(rows) ;;
  table) python3 -I "$here/table.py" "$root" ;;
  *) echo "setup, run or table" >&2; exit 2 ;;
esac
