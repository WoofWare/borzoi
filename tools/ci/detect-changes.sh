#!/usr/bin/env bash
#
# CI change detection: decide which workspace areas a change touches, so the
# downstream jobs in `.github/workflows/ci.yml` can gate on the result. This
# replaces the dorny/paths-filter action with plain git — no external action,
# no un-retried network fetch, and an explicit failure mode we control.
#
# Emits `name=true|false` for every filter to `$GITHUB_OUTPUT` (or to stdout
# when that is unset). Change detection is an optimization, so it FAILS OPEN:
# when there is no diff base — an event other than the two below, a base
# variable left empty, or a fetch that left the base commit absent — every
# filter is reported `true` and the full suite runs, as it is when git cannot
# list the changes. Wasted CI time is
# acceptable; silently skipping a job that should have run is not.
#
# Environment:
#   GITHUB_EVENT_NAME            "pull_request" or "merge_group"; any other
#                                value (or none) fails open
#   GITHUB_PR_BASE_SHA           base commit, for pull_request events
#   GITHUB_MERGE_GROUP_BASE_SHA  the commit the merge-queue entry is built on
#                                (main, or the entry ahead of it), for
#                                merge_group events
#   GITHUB_OUTPUT                file to append `name=value` lines to; stdout
#                                if unset
#
# Subcommand (for tests):
#   classify   read a newline-separated changed-file list on stdin and emit the
#              filter results, skipping git/base resolution entirely.
#   table-rows read a `git diff -U0` of the hostile-coverage table on stdin and
#              print the paths of its changed rows, or exit 1 where the diff
#              holds anything but well-formed, owned rows.

set -euo pipefail

# Each filter maps to one or more path prefixes. Keep them in lockstep with
# the per-job gates in ci.yml.
filter_prefixes() {
  case "$1" in
    # crates/print's correctness oracle is in crates/cst's tests, which grade
    # it against FCS, so the printer lives under cst's filter. So does the wire
    # form of its trees, whose tests are over that oracle's generator and read
    # the format's document. The wire form of crates/cst's facades is tested
    # beside them.
    cst)       echo "crates/cst crates/print crates/print-wire docs/print-wire.md crates/syntax-wire docs/syntax-wire.md" ;;
    # Doggerel consumes the parser and printer. Its tests and their hostile
    # censuses live under crates/cst but only need the generator gate.
    generator) echo "crates/generator docs/generator-protocol.md docs/generator-manifest.md crates/cst/tests/all/generator crates/cst/tests/manifests/hostile/generate_command.txt crates/cst/tests/manifests/hostile/generate_step.txt" ;;
    # The condition/property oracle and the workload oracle exist solely for
    # crates/msbuild's differential tests, so they live under its filter
    # (mirrors nuget). crates/msbuild's corpus differential and its restore
    # cone census read NuGet's settings and write its restore graph through
    # crates/nuget, so that crate is in this filter as well as nuget's.
    # crates/msbuild's `doggerel_step_diff` evaluates projects that use Doggerel's
    # MSBuild step and its package, so their sources are in this filter as well
    # as generator's.
    msbuild)   echo "crates/msbuild tools/msbuild-condition-oracle tools/workload-oracle crates/nuget crates/generator/command/msbuild crates/generator/package" ;;
    # crates/assembly's `pdb_build_documents` reads fsc's arguments through
    # the condition oracle, so the oracle is under this filter as well as
    # msbuild's.
    assembly)  echo "crates/assembly tools/msbuild-condition-oracle" ;;
    # The inheritdoc oracle exists solely for crates/lsp's differential
    # tests, so both live under one filter (mirrors nuget). crates/lsp's
    # restore-graph fixtures grade crates/nuget's dgspec resolver against the
    # nuget oracle, so both of those are in this filter as well as nuget's.
    lsp)       echo "crates/lsp tools/inheritdoc-oracle crates/nuget tools/nuget-oracle tools/build-question-logger" ;;
    sema)      echo "crates/sema" ;;
    # The oracle tool exists solely for crates/nuget's differential tests,
    # so both live under one filter.
    nuget)     echo "crates/nuget tools/nuget-oracle" ;;
    astgen)    echo "tools/astgen" ;;
    stats)     echo "tools/stats" ;;
    fcs)       echo "tools/fcs-dump tools/fcs-dump-legacy" ;;
    sidecar)   echo "tools/csharp-sidecar tools/csharp-sidecar.tests" ;;
    # crates/spawn (every test harness shells out through it),
    # crates/oracle-harness (drives every resident oracle) and crates/verdict
    # (the answer types the evaluating crates publish) underpin the whole
    # suite, so — like the build-config entries — a change to any of them runs
    # everything, but for the hostile-coverage table, whose row edits count as
    # their rows' paths (see HOSTILE_TABLE). Each still has its own test job,
    # gated on `workspace`.
    # The mutation-testing sandbox's scripts and configuration are held to their
    # refusal tests by crates/oracle-harness's suite, so a change to one runs
    # that job too. A set's manifest or `equivalent.tsv` is read by no test;
    # `test-mutants`, which runs on every change, checks those.
    workspace) echo "Cargo.toml Cargo.lock flake.nix flake.lock nix rust-toolchain.toml .github/workflows tools/ci crates/spawn crates/oracle-harness crates/verdict .cargo/mutants.toml tools/mutants/canary.sh tools/mutants/canary-runner.sh tools/mutants/canary.test.sh tools/mutants/inner.sh tools/mutants/run.sh tools/mutants/sets.sh tools/mutants/sets.test.sh tools/mutants/sets.tsv tools/mutants/stage.sh tools/mutants/stage.test.sh" ;;
    *)         echo "filter_prefixes: unknown filter '$1'" >&2; exit 2 ;;
  esac
}

FILTERS="cst generator msbuild assembly lsp sema nuget astgen stats fcs sidecar workspace"

matches_prefix() { # path space-separated-prefixes
  local prefix
  for prefix in $2; do
    if [[ "$1" == "$prefix" || "$1" == "$prefix"/* ]]; then return 0; fi
  done
  return 1
}

# Read a changed-file list on stdin; print "name=true|false" per filter.
classify() {
  local changed name prefixes line matched generator
  changed="$(cat)"
  generator="$(filter_prefixes generator)"
  for name in $FILTERS; do
    prefixes="$(filter_prefixes "$name")"
    matched=false
    while IFS= read -r line; do
      [[ -n "$line" ]] || continue
      # Exclude only this path. A second path in the diff can still select cst.
      if [[ "$name" == cst ]] && matches_prefix "$line" "$generator"; then continue; fi
      if matches_prefix "$line" "$prefixes"; then
        matched=true
        break
      fi
    done <<<"$changed"
    printf '%s=%s\n' "$name" "$matched"
  done
}

all_true() {
  local name
  for name in $FILTERS; do printf '%s=true\n' "$name"; done
}

# Print this event's diff base on stdout, or return non-zero to signal "fail
# open" (base unresolved).
diff_base() {
  local base
  case "${GITHUB_EVENT_NAME:-}" in
    pull_request) base="${GITHUB_PR_BASE_SHA:-}" ;;
    merge_group)  base="${GITHUB_MERGE_GROUP_BASE_SHA:-}" ;;
    *)
      echo "detect-changes: no diff base for event '${GITHUB_EVENT_NAME:-}'; failing open." >&2
      return 1
      ;;
  esac
  if [[ -z "$base" || "$base" =~ ^0+$ ]] || ! git cat-file -e "${base}^{commit}" 2>/dev/null; then
    echo "detect-changes: diff base unavailable ('${base}'); failing open." >&2
    return 1
  fi
  printf '%s\n' "$base"
}

# Print the files changed between the base and HEAD. A two-dot
# `git diff <base> HEAD` compares the two tips directly: correct for PR merge
# refs and merge-queue commits, and safe should the base ever not be an
# ancestor of HEAD, where it can only over-report, never miss a changed path.
# A three-dot diff would instead start from the merge base and silently drop
# files that differ between the two tips. `--no-renames` so a file moved
# between crates flags both its source and destination areas.
changed_files() { # base
  git diff --name-only --no-renames "$1" HEAD
}

# The hostile-coverage table. It sits under crates/oracle-harness, a
# `workspace` prefix, but a row is read only by the harness in the row's own
# file (`hostile::coverage::open(file!(), ..)`) and by the `hostile::` tests,
# which the lint job runs on every change. So a change to the table that only
# adds, removes or edits rows counts as a change to each such row's path. That
# leans on the lint job staying ungated and required: a row edit that breaks
# the table as a whole (its order, a duplicate, a detail's grammar) breaks
# every harness's `open`, and only lint's `hostile::` tests are sure to run.
HOSTILE_TABLE="crates/oracle-harness/src/hostile/boundaries.tsv"

# Print the path of every row the table's diff between the base and HEAD
# removes or adds, one per line, or return non-zero when the diff holds
# anything else: a comment, a blank or malformed line, a row whose path no
# filter owns, a header other than the plain ones of a content edit (a mode
# change, a created or deleted file, a binary file), a missing final newline,
# or a diff git could not produce. Well-formed is the row's shape (three
# tab-separated fields, a known status, a non-empty detail, a path of plain
# segments under crates/<name>/); the detail's grammar is the lint job's to
# check.
hostile_table_rows() { # base
  local diff
  diff="$(git -c core.quotePath=false diff --no-ext-diff --no-textconv --no-color \
    --no-renames -U0 "$1" HEAD -- "$HOSTILE_TABLE")" || return 1
  table_row_paths <<<"$diff"
}

# The pure half of `hostile_table_rows`: read the table's `-U0` diff on stdin.
table_row_paths() {
  local line content path status detail rest in_hunk=false any=false
  local -a paths=()
  while IFS= read -r line; do
    if [[ "$in_hunk" == false ]]; then
      case "$line" in
        "diff --git "* | "index "* | "--- "* | "+++ "*) continue ;;
        "@@ "*) in_hunk=true; continue ;;
        *) return 1 ;;
      esac
    fi
    case "$line" in
      "@@ "*) continue ;;
      [-+]*) content="${line:1}" ;;
      *) return 1 ;;
    esac
    IFS=$'\t' read -r path status detail rest <<<"$content"
    [[ "$content" == "$path"$'\t'"$status"$'\t'"$detail" && -n "$detail" ]] || return 1
    case "$status" in pending | not-applicable | draws) ;; *) return 1 ;; esac
    [[ "$path" =~ ^crates/[A-Za-z0-9_-]+(/[A-Za-z0-9_-][A-Za-z0-9_.-]*)+$ ]] || return 1
    [[ "$(classify <<<"$path")" == *"=true"* ]] || return 1
    paths+=("$path")
    any=true
  done
  [[ "$any" == true ]] || return 1
  printf '%s\n' "${paths[@]}"
}

# The changed-file list for `classify`: the files changed since the base, with
# the hostile-coverage table replaced by the paths of its changed rows when
# `hostile_table_rows` can read them, and kept as itself otherwise.
changed_paths() { # base
  local changed rows line
  changed="$(changed_files "$1")" || return 1
  if ! grep -qxF "$HOSTILE_TABLE" <<<"$changed"; then
    printf '%s\n' "$changed"
    return
  fi
  if ! rows="$(hostile_table_rows "$1")"; then
    echo "detect-changes: $HOSTILE_TABLE changed in more than its rows; it counts as itself." >&2
    printf '%s\n' "$changed"
    return
  fi
  echo "detect-changes: $HOSTILE_TABLE changed only in rows; it counts as their paths." >&2
  while IFS= read -r line; do
    [[ "$line" == "$HOSTILE_TABLE" ]] || printf '%s\n' "$line"
  done <<<"$changed"
  printf '%s\n' "$rows"
}

write_results() {
  if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
    cat >> "$GITHUB_OUTPUT"
  else
    cat
  fi
}

main() {
  local base changed
  if base="$(diff_base)" && changed="$(changed_paths "$base")"; then
    echo "detect-changes: changed paths since base:" >&2
    printf '%s\n' "${changed:-  (none)}" >&2
    classify <<<"$changed"
  else
    all_true
  fi
}

case "${1:-}" in
  classify) classify ;;
  table-rows) table_row_paths ;;
  "")       main | write_results ;;
  *)        echo "usage: $0 [classify | table-rows]" >&2; exit 2 ;;
esac
