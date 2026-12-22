#!/usr/bin/env bash
#
# Tests for detect-changes.sh: the pure path-matching (`classify`) and the
# base-resolution / fail-open behaviour (against throwaway git repos).

set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
script="$here/detect-changes.sh"
fails=0

assert_eq() { # name expected actual
  if [[ "$2" == "$3" ]]; then
    printf 'ok   - %s\n' "$1"
  else
    printf 'FAIL - %s\n    expected: [%s]\n    actual:   [%s]\n' "$1" "$2" "$3"
    fails=$((fails + 1))
  fi
}

# Expected result string for a given set of true filters, in the same
# sorted/space-joined shape the runners below produce.
expect() { # true-filters...
  local f out=""
  for f in assembly astgen cst fcs lsp msbuild nuget sema sidecar stats workspace; do
    if [[ " $* " == *" $f "* ]]; then out+="$f=true "; else out+="$f=false "; fi
  done
  printf '%s' "$out"
}

# Run `classify` over a newline-separated file list; normalise to sorted+joined.
classify() { printf '%s\n' "$1" | bash "$script" classify | sort | tr '\n' ' '; }

# --- classify: path matching -------------------------------------------------

assert_eq "single crate file"        "$(expect cst)"           "$(classify 'crates/cst/src/lexer/mod.rs')"
assert_eq "multiple crates + ignored" "$(expect cst lsp)"      "$(classify $'crates/cst/a.rs\ncrates/lsp/b.rs\nREADME.md')"
assert_eq "exact workspace file"     "$(expect workspace)"     "$(classify 'Cargo.toml')"
assert_eq "nix dir"                  "$(expect workspace)"     "$(classify 'nix/deps.json')"
assert_eq "ci workflow file"         "$(expect workspace)"     "$(classify '.github/workflows/ci.yml')"
assert_eq "stats workflow file"      "$(expect workspace)"     "$(classify '.github/workflows/stats.yml')"
assert_eq "this script (tools/ci)"   "$(expect workspace)"     "$(classify 'tools/ci/detect-changes.sh')"
assert_eq "stats tool"               "$(expect stats)"         "$(classify 'tools/stats/src/lib.rs')"
assert_eq "astgen tool"              "$(expect astgen)"        "$(classify 'tools/astgen/src/lib.rs')"
assert_eq "fcs-dump tool"            "$(expect fcs)"           "$(classify 'tools/fcs-dump/Program.fs')"
assert_eq "legacy fcs-dump tool"     "$(expect fcs)"           "$(classify 'tools/fcs-dump-legacy/Program.fs')"
assert_eq "sidecar prod"             "$(expect sidecar)"       "$(classify 'tools/csharp-sidecar/Foo.cs')"
assert_eq "sidecar tests"            "$(expect sidecar)"       "$(classify 'tools/csharp-sidecar.tests/Bar.cs')"
assert_eq "nuget crate"              "$(expect lsp msbuild nuget)" "$(classify 'crates/nuget/src/version.rs')"
assert_eq "nuget oracle tool"        "$(expect lsp nuget)"     "$(classify 'tools/nuget-oracle/Program.fs')"
assert_eq "inheritdoc oracle tool"    "$(expect lsp)"           "$(classify 'tools/inheritdoc-oracle/Program.cs')"
# The generated facade lives under crates/cst, so a hand-edit there is a `cst`
# change; the staleness gate (test-astgen) runs on `cst` too, catching it.
assert_eq "generated facade is cst"  "$(expect cst)"           "$(classify 'crates/cst/src/syntax/generated/union_types.rs')"
assert_eq "nothing changed"          "$(expect)"               "$(classify '')"
# Prefix-boundary guards: a sibling dir that shares a name prefix must NOT match.
assert_eq "crates/cstfoo is not cst" "$(expect)"               "$(classify 'crates/cstfoo/x.rs')"
assert_eq "tools/astgenfoo not astgen" "$(expect)"             "$(classify 'tools/astgenfoo/x.rs')"
assert_eq "tools/statsfoo not stats" "$(expect)"              "$(classify 'tools/statsfoo/x.rs')"
assert_eq "csharp-sidecar-extra"     "$(expect)"               "$(classify 'tools/csharp-sidecar-extra/x.cs')"
assert_eq "nuget-oracle-extra"       "$(expect)"               "$(classify 'tools/nuget-oracle-extra/x.fs')"
# Crates/tools routed after the initial gate set.
assert_eq "print routes to cst"       "$(expect cst)"           "$(classify 'crates/print/src/print.rs')"
assert_eq "crates/printfoo is not print" "$(expect)"           "$(classify 'crates/printfoo/x.rs')"
assert_eq "sema crate"               "$(expect sema)"          "$(classify 'crates/sema/src/infer/mod.rs')"
assert_eq "spawn is workspace"       "$(expect workspace)"     "$(classify 'crates/spawn/src/lib.rs')"
assert_eq "oracle-harness is workspace" "$(expect workspace)"  "$(classify 'crates/oracle-harness/src/lib.rs')"
assert_eq "mutation canary is workspace" "$(expect workspace)" "$(classify 'tools/mutants/canary.sh')"
assert_eq "mutants config is workspace" "$(expect workspace)"  "$(classify '.cargo/mutants.toml')"
assert_eq "mutation set table is workspace" "$(expect workspace)" "$(classify 'tools/mutants/sets.tsv')"
assert_eq "a mutation manifest runs no crate job" "$(expect)" "$(classify 'tools/mutants/manifests/nuget-regular-file.txt')"
assert_eq "equivalent.tsv runs no crate job" "$(expect)" "$(classify 'tools/mutants/equivalent.tsv')"
# Every script the oracle-harness suite runs is routed there.
for mutants_script in "$here"/../mutants/*.sh; do
  rel="tools/mutants/$(basename "$mutants_script")"
  assert_eq "$rel is workspace" "$(expect workspace)" "$(classify "$rel")"
done
assert_eq "msbuild-condition-oracle" "$(expect msbuild)"       "$(classify 'tools/msbuild-condition-oracle/Program.fs')"
assert_eq "crates/semafoo is not sema" "$(expect)"             "$(classify 'crates/semafoo/x.rs')"
assert_eq "spawnfoo is not spawn"    "$(expect)"               "$(classify 'crates/spawnfoo/x.rs')"
assert_eq "verdict is workspace"     "$(expect workspace)"     "$(classify 'crates/verdict/src/lib.rs')"
assert_eq "verdictfoo is not verdict" "$(expect)"              "$(classify 'crates/verdictfoo/x.rs')"
assert_eq "msbuild-cond-oracle-extra" "$(expect)"              "$(classify 'tools/msbuild-condition-oracle-extra/x.fs')"
assert_eq "workload-oracle"          "$(expect msbuild)"       "$(classify 'tools/workload-oracle/Program.fs')"
assert_eq "workload-oracle-extra"    "$(expect)"               "$(classify 'tools/workload-oracle-extra/x.fs')"

# --- table-rows: reading the hostile-coverage table's diff ---------------------
# Print the row paths `table-rows` reads from a diff, or `refused`.
table_rows() {
  local out
  if out="$(printf '%s' "$1" | bash "$script" table-rows)"; then printf '%s' "$out" | tr '\n' ' '; else printf refused; fi
}
diff_head=$'diff --git a/t b/t\nindex 1..2 100644\n--- a/t\n+++ b/t\n'
assert_eq "table-rows: a removed and an added row" "crates/cst/a.rs crates/sema/b.rs" \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n-crates/cst/a.rs\tpending\t3\n+crates/sema/b.rs\tpending\t3\n')"
assert_eq "table-rows: two hunks" "crates/cst/a.rs crates/lsp/b.rs" \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n-crates/cst/a.rs\tpending\t3\n@@ -9 +9 @@\n+crates/lsp/b.rs\tpending\t3\n')"
assert_eq "table-rows: an empty diff is refused" refused "$(table_rows '')"
assert_eq "table-rows: headers alone are refused" refused "$(table_rows "$diff_head")"
assert_eq "table-rows: an unknown header is refused" refused \
  "$(table_rows $'old mode 100644\nnew mode 100755\n')"
assert_eq "table-rows: a created file's header is refused" refused \
  "$(table_rows $'diff --git a/t b/t\nnew file mode 100644\nindex 0..2\n--- /dev/null\n+++ b/t\n@@ -0,0 +1 @@\n+crates/cst/a.rs\tpending\t3\n')"
assert_eq "table-rows: a mode change beside a row edit is refused" refused \
  "$(table_rows $'diff --git a/t b/t\nold mode 100644\nnew mode 100755\nindex 1..2\n--- a/t\n+++ b/t\n@@ -1 +1 @@\n+crates/cst/a.rs\tpending\t3\n')"
assert_eq "table-rows: a header line inside a hunk is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\tpending\t3\nindex 1..2\n')"
assert_eq "table-rows: a removed line spelt like a header is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n--- crates/cst/a.rs\tpending\t3\n')"
assert_eq "table-rows: a context line is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n crates/cst/a.rs\tpending\t3\n')"
assert_eq "table-rows: a lost final newline is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\tpending\t3\n\\ No newline at end of file\n')"
assert_eq "table-rows: a trailing tab is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\tpending\t3\t\n')"
assert_eq "table-rows: a leading tab is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+\tcrates/cst/a.rs\tpending\t3\n')"
assert_eq "table-rows: an empty detail is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\tpending\t\n')"
assert_eq "table-rows: a path with spaces is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a b.rs\tpending\t3\n')"
assert_eq "table-rows: a bare crate directory is refused" refused \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst\tpending\t3\n')"
assert_eq "table-rows: a detail with spaces is a row" "crates/cst/a.rs" \
  "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\tnot-applicable\ta closed grid of names\n')"
for status in pending not-applicable draws; do
  assert_eq "table-rows: status $status is a row" "crates/cst/a.rs" \
    "$(table_rows "${diff_head}"$'@@ -1 +1 @@\n+crates/cst/a.rs\t'"$status"$'\tx\n')"
done

# --- base resolution / fail-open (real git repos) ----------------------------

repo="$(mktemp -d)"
trap 'rm -rf "$repo" "${fp:-}" "${ht:-}" "${broken_git:-}" "${tc:-}"' EXIT
git init -q "$repo"
git -C "$repo" config user.email ci@test
git -C "$repo" config user.name ci
git -C "$repo" config commit.gpgsign false

mkdir -p "$repo/crates/cst"
echo a > "$repo/crates/cst/a.rs"
git -C "$repo" add -A
git -C "$repo" commit -q -m c1
base="$(git -C "$repo" rev-parse HEAD)"

mkdir -p "$repo/crates/lsp"
echo b > "$repo/crates/lsp/b.rs"
git -C "$repo" add -A
git -C "$repo" commit -q -m c2

# The detector's inputs. This suite itself runs under GitHub Actions, which
# exports the real event's values, so every invocation below starts by
# clearing all of them: each case's environment is exactly what it states.
clean_env=(env -u GITHUB_OUTPUT -u GITHUB_EVENT_NAME -u GITHUB_PR_BASE_SHA -u GITHUB_MERGE_GROUP_BASE_SHA)

# Run the default (CI) path inside the repo with a given environment; capture
# only the name=value lines (logs go to stderr), normalised to sorted+joined.
run() { # env-assignments...
  ( cd "$repo" && "${clean_env[@]}" "$@" bash "$script" ) 2>/dev/null | sort | tr '\n' ' '
}

assert_eq "merge_group diff (base=c1)" "$(expect lsp)" \
  "$(run GITHUB_EVENT_NAME=merge_group GITHUB_MERGE_GROUP_BASE_SHA="$base")"
assert_eq "pull_request diff (base=c1)" "$(expect lsp)" \
  "$(run GITHUB_EVENT_NAME=pull_request GITHUB_PR_BASE_SHA="$base")"
everything="$(expect cst msbuild assembly lsp sema nuget astgen stats fcs sidecar workspace)"
assert_eq "fail-open: empty base" "$everything" \
  "$(run GITHUB_EVENT_NAME=merge_group GITHUB_MERGE_GROUP_BASE_SHA=)"
assert_eq "fail-open: all-zeros base" "$everything" \
  "$(run GITHUB_EVENT_NAME=merge_group GITHUB_MERGE_GROUP_BASE_SHA=0000000000000000000000000000000000000000)"
assert_eq "fail-open: unknown base sha" "$everything" \
  "$(run GITHUB_EVENT_NAME=merge_group GITHUB_MERGE_GROUP_BASE_SHA=deadbeefdeadbeefdeadbeefdeadbeefdeadbeef)"
# Each event reads only its own base variable: a base supplied under another
# event's name must not be picked up.
assert_eq "fail-open: PR base under merge_group" "$everything" \
  "$(run GITHUB_EVENT_NAME=merge_group GITHUB_PR_BASE_SHA="$base")"
assert_eq "fail-open: merge-group base under pull_request" "$everything" \
  "$(run GITHUB_EVENT_NAME=pull_request GITHUB_MERGE_GROUP_BASE_SHA="$base")"
# An event with no diff base of its own (a push, the nightly schedule, a manual
# dispatch, or no event at all) runs everything, whatever base variables happen
# to be set.
assert_eq "fail-open: push" "$everything" \
  "$(run GITHUB_EVENT_NAME=push GITHUB_PR_BASE_SHA="$base" GITHUB_MERGE_GROUP_BASE_SHA="$base")"
assert_eq "fail-open: schedule" "$everything" \
  "$(run GITHUB_EVENT_NAME=schedule GITHUB_PR_BASE_SHA="$base" GITHUB_MERGE_GROUP_BASE_SHA="$base")"
assert_eq "fail-open: workflow_dispatch" "$everything" \
  "$(run GITHUB_EVENT_NAME=workflow_dispatch GITHUB_PR_BASE_SHA="$base" GITHUB_MERGE_GROUP_BASE_SHA="$base")"
assert_eq "fail-open: no event name" "$everything" \
  "$(run GITHUB_PR_BASE_SHA="$base" GITHUB_MERGE_GROUP_BASE_SHA="$base")"

# --- non-ancestor base ---------------------------------------------------------
# Should a base ever not be an ancestor of HEAD, the diff must compare the two
# tips directly (two-dot), not from their merge base (three-dot) — otherwise
# files that differ between the base and HEAD are missed and their gated jobs
# wrongly skipped.
fp="$(mktemp -d)"
git init -q "$fp"
git -C "$fp" config user.email ci@test
git -C "$fp" config user.name ci
git -C "$fp" config commit.gpgsign false
mkdir -p "$fp/crates/lsp"
echo k > "$fp/crates/lsp/keep.rs"
git -C "$fp" add -A
git -C "$fp" commit -q -m mergebase
mergebase="$(git -C "$fp" rev-parse HEAD)"
mkdir -p "$fp/crates/cst"
echo o > "$fp/crates/cst/old.rs"
git -C "$fp" add -A
git -C "$fp" commit -q -m oldtip
oldtip="$(git -C "$fp" rev-parse HEAD)"
# Diverge from the merge base: HEAD becomes a tip that does NOT descend from
# oldtip (oldtip's crates/cst/old.rs is absent here; a crates/msbuild file is new).
git -C "$fp" checkout -q "$mergebase"
mkdir -p "$fp/crates/msbuild"
echo n > "$fp/crates/msbuild/new.rs"
git -C "$fp" add -A
git -C "$fp" commit -q -m newtip

fp_run() { ( cd "$fp" && "${clean_env[@]}" "$@" bash "$script" ) 2>/dev/null | sort | tr '\n' ' '; }
assert_eq "non-ancestor: old tip..HEAD (cst removed + msbuild added)" \
  "$(expect cst msbuild)" \
  "$(fp_run GITHUB_EVENT_NAME=merge_group GITHUB_MERGE_GROUP_BASE_SHA="$oldtip")"

# --- the hostile-coverage table: a row edit counts as its own path ------------
# A diff that only adds, removes or edits well-formed rows whose paths some
# filter owns selects those paths' filters, old and new; anything else in the
# table's diff keeps the table as itself, under `workspace`.
table="crates/oracle-harness/src/hostile/boundaries.tsv"
ht="$(mktemp -d)"
git init -q "$ht"
git -C "$ht" config user.email ci@test
git -C "$ht" config user.name ci
git -C "$ht" config commit.gpgsign false
mkdir -p "$ht/$(dirname "$table")" "$ht/crates/oracle-harness/src/hostile"
printf '# the header\n#\ncrates/cst/tests/all/a_sweep.rs\tpending\t3\n' > "$ht/$table"
echo c > "$ht/crates/oracle-harness/src/hostile/coverage.rs"
git -C "$ht" add -A
git -C "$ht" commit -q -m table-base
table_base="$(git -C "$ht" rev-parse HEAD)"

# Commit the working tree on a branch from the base, run the detector for a
# pull request (or the given event) against the base, and return to the base.
ht_case() { # name expected setup-command...
  ht_event pull_request GITHUB_PR_BASE_SHA "$@"
}
ht_event() { # event base-variable name expected setup-command...
  local event="$1" base_var="$2" name="$3" expected="$4"
  shift 4
  git -C "$ht" checkout -q --detach "$table_base"
  ( cd "$ht" && "$@" )
  git -C "$ht" add -A
  git -C "$ht" commit -q --allow-empty -m case
  assert_eq "hostile table: $name" "$expected" \
    "$( ( cd "$ht" && "${clean_env[@]}" GITHUB_EVENT_NAME="$event" "$base_var=$table_base" bash "$script" ) 2>/dev/null | sort | tr '\n' ' ')"
  git -C "$ht" checkout -q --detach "$table_base"
}
add_row() { printf '%s\n' "$1" >> "$table"; }

ht_case "an added nuget row selects nuget's filters" "$(expect lsp msbuild nuget)" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'
ht_event merge_group GITHUB_MERGE_GROUP_BASE_SHA "a merge-queue diff reads the table too" "$(expect lsp msbuild nuget)" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'
ht_case "an edited row selects its path's filter" "$(expect cst)" \
  sed -i 's/\tpending\t3$/\tpending\t2/' "$table"
ht_case "a moved row selects the old and the new path's filters" "$(expect cst sema)" \
  sed -i 's|^crates/cst/tests/all/a_sweep.rs|crates/sema/tests/all/a_sweep.rs|' "$table"
ht_case "a removed row selects its path's filter" "$(expect cst)" \
  sed -i '/^crates\/cst/d' "$table"
ht_case "a row for a workspace crate selects workspace" "$(expect workspace)" \
  add_row $'crates/spawn/src/a_sweep.rs\tpending\t2'
everything_but_none="$(expect workspace)"
ht_case "an edited comment is the table itself" "$everything_but_none" \
  sed -i 's/^# the header$/# a header/' "$table"
ht_case "an added blank line is the table itself" "$everything_but_none" add_row ''
ht_case "a row of two fields is the table itself" "$everything_but_none" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending'
ht_case "a row of four fields is the table itself" "$everything_but_none" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2\tx'
ht_case "an empty field is the table itself" "$everything_but_none" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\t\tpending\t2'
ht_case "an unknown status is the table itself" "$everything_but_none" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tdone\t2'
ht_case "a path with a dot segment is the table itself" "$everything_but_none" \
  add_row $'crates/nuget/../cst/x.rs\tpending\t2'
ht_case "a row for crates/corpus-diff (no filter) is the table itself" "$everything_but_none" \
  add_row $'crates/corpus-diff/tests/a_sweep.rs\tpending\t3'
ht_case "a row outside crates/ is the table itself" "$everything_but_none" \
  add_row $'tools/stats/src/a_sweep.rs\tpending\t3'
ht_case "a row for crates/oracle-harness selects workspace" "$everything_but_none" \
  add_row $'crates/oracle-harness/src/a_sweep.rs\tpending\t2'
ht_case "a lost final newline is the table itself" "$everything_but_none" \
  bash -c "printf '%s' \"\$(cat $table)\" > $table"
ht_case "a mode change is the table itself" "$everything_but_none" chmod +x "$table"
ht_case "a deleted table is the table itself" "$everything_but_none" rm "$table"
# A git whose `diff --name-only` fails: the detector cannot list the changes,
# so it fails open.
broken_git="$(mktemp -d)"
printf '#!/usr/bin/env bash\nif [[ " $* " == *" --name-only "* ]]; then exit 1; fi\nexec %q "$@"\n' \
  "$(command -v git)" > "$broken_git/git"
chmod +x "$broken_git/git"
assert_eq "fail-open: git cannot list the changes" "$everything" \
  "$( ( cd "$repo" && "${clean_env[@]}" PATH="$broken_git:$PATH" GITHUB_EVENT_NAME=pull_request GITHUB_PR_BASE_SHA="$base" bash "$script" ) 2>/dev/null | sort | tr '\n' ' ')"
both() { add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'; echo d >> crates/oracle-harness/src/hostile/coverage.rs; }
ht_case "a row edit beside a change to coverage.rs selects workspace too" \
  "$(expect lsp msbuild nuget workspace)" both
lsp_and_row() { add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'; mkdir -p crates/cst; echo x > crates/cst/x.rs; }
ht_case "a row edit beside a crate change selects both" "$(expect cst lsp msbuild nuget)" lsp_and_row

# --- $GITHUB_OUTPUT sink -----------------------------------------------------

out="$repo/gh_output"
: > "$out"
( cd "$repo" && "${clean_env[@]}" GITHUB_OUTPUT="$out" GITHUB_EVENT_NAME=pull_request GITHUB_PR_BASE_SHA="$base" bash "$script" ) >/dev/null 2>&1
assert_eq "writes to GITHUB_OUTPUT" "$(expect lsp)" "$(sort "$out" | tr '\n' ' ')"

# --- coverage guard: every workspace crate must route to a filter ------------
# A crate reachable by no filter silently skips its tests on a crate-only change
# — the bug that had left sema/spawn/oracle-harness untested. Enumerate the real
# crates/* dirs and assert each maps to at least one filter, with an explicit
# exemption for crates whose tests run in a job that no change filter gates.
repo_root="$(cd "$here/../.." && pwd)"
# corpus-diff: no change filter gates it, because the corpus-diff job, which
# runs its tests through tools/ci/project-corpus-gate.sh, runs on every pull
# request.
crate_is_ci_exempt() { case "$1" in corpus-diff) return 0 ;; *) return 1 ;; esac; }
for cdir in "$repo_root"/crates/*/; do
  cname="$(basename "$cdir")"
  if [[ "$(classify "crates/$cname/__probe__.rs")" == *"=true"* ]]; then
    assert_eq "crate '$cname' routes to a filter" routed routed
  elif crate_is_ci_exempt "$cname"; then
    assert_eq "crate '$cname' is intentionally CI-exempt" exempt exempt
  else
    assert_eq "crate '$cname' routes to a filter" routed \
      "UNROUTED — add a filter prefix in detect-changes.sh (or exempt it here)"
  fi
done

# --- test coverage: every workspace member's tests run in some test job -------
# A member that routes to a filter and feeds the aggregate can still have no
# job that runs its tests. `untested_members` prints the package name of every
# member of the workspace in <root>/Cargo.toml that no `test-*` job of
# <workflow> runs whole.
#
# A run counts only in shapes read here; any other shape counts for nothing.
# It is a line, after lines ending in `\` are joined, that is exactly
# `cargo test` (after `nix develop --command` or `nix develop -c` at most)
# followed only by packages (`-p`, `--package`, `--package=`), a profile,
# features or one of a few flags that select no subset of tests. Any other
# word (`--lib`, `--test`, `--no-run`, a name filter, `--` and what follows)
# makes the line count for no package. The line is in the literal (`|` or
# `|-`) `run:` block, or the one-line `run:`, of a step with no
# `continue-on-error` or `shell:`. Every other line of that block must be a
# `cargo test` of plain words too (letters, digits and `_=.,:/@-`, so no shell
# syntax), a comment or blank: any other line could keep a later one from
# running or its failure from failing the step, so the step counts for
# nothing. The step's `if:` is absent, or is the change gate's and a step with
# `id: gate` comes before it in the same job; whether that step runs, and
# opens the gate for the package's crate, is not checked. The step is in a
# `test-*` job with no job-level `if:`, `continue-on-error` or `defaults:`, in
# a workflow with no top-level `defaults:`.
#
# Members are read from the `members = [` list, one quoted path per line, and
# each member's `[package]` `name = "…"` line, without cargo (this runs
# outside nix develop). A member that cannot be read, a glob among them, is
# printed as `unreadable: <path>`, and a list with no member read as
# `unreadable: members`.
untested_members() { # root workflow
  local root="$1" workflow="$2" member name tested
  tested="$(awk '
    function end_step() {
      if (!step_bad && (step_if == "" ||
          (job_has_gate && (step_if == gate || step_if == gate_uncancelled))))
        job_pkgs = job_pkgs step_pkgs
      if (step_id == "gate") job_has_gate = 1
      step_pkgs = ""; step_if = ""; step_id = ""; step_bad = 0; in_run = 0; cont = ""
    }
    function end_job() {
      end_step()
      if (job ~ /^test-/ && !job_bad) all = all job_pkgs
      job = ""; job_pkgs = ""; job_bad = 0; job_has_gate = 0
    }
    function line_of_run(line,   w, m, j, a, got) {
      if (line ~ /^[[:space:]]*(#|$)/) return
      m = split(line, w, /[[:space:]]+/)
      j = 1
      if (w[j] == "") j++
      if (w[j] == "nix" && w[j + 1] == "develop" && (w[j + 2] == "--command" || w[j + 2] == "-c")) j += 3
      if (line ~ /[^A-Za-z0-9_=.,:\/@[:space:]-]/ || w[j] != "cargo" || w[j + 1] != "test") {
        step_bad = 1
        return
      }
      got = ""
      for (j += 2; j <= m; j++) {
        a = w[j]
        if (a == "") continue
        if (a == "-p" || a == "--package") { got = got w[++j] "\n"; continue }
        if (a ~ /^--package=/) { sub(/^--package=/, "", a); got = got a "\n"; continue }
        if (a == "--profile" || a == "--features" || a == "-F") { j++; continue }
        if (a ~ /^--(profile|features)=/) continue
        if (a ~ /^(--verbose|-v|--locked|--frozen|--offline|--all-features|--release|--no-fail-fast|--quiet|-q)$/) continue
        return
      }
      step_pkgs = step_pkgs got
    }
    BEGIN {
      gate = "steps.gate.outputs.run == '\''true'\''"
      gate_uncancelled = "${{ !cancelled() && " gate " }}"
    }
    /^defaults:/ { workflow_bad = 1 }
    /^  [A-Za-z0-9_-]+:[[:space:]]*(#.*)?$/ { end_job(); job = $1; sub(/:.*/, "", job); next }
    /^    (if|continue-on-error|defaults):/ { job_bad = 1; next }
    /^      - / { end_step(); sub(/^      - /, "        ") }
    /^        [A-Za-z0-9_-]+:/ {
      in_run = 0
      key = $0; sub(/^        /, "", key); value = key
      sub(/:.*/, "", key); sub(/^[^:]*:[[:space:]]*/, "", value); sub(/[[:space:]]+$/, "", value)
      if (key == "if") step_if = value
      else if (key == "id") step_id = value
      else if (key == "continue-on-error" || key == "shell") step_bad = 1
      else if (key == "run") {
        if (value == "|" || value == "|-") in_run = 1
        else line_of_run(value)
      }
      next
    }
    in_run && (/^          / || /^[[:space:]]*$/) {
      line = $0
      sub(/^[[:space:]]+/, "", line)
      if (line ~ /\\$/) { cont = cont substr(line, 1, length(line) - 1) " "; next }
      line_of_run(cont line)
      cont = ""
      next
    }
    /^      [^ ]/ || /^    [^ ]/ { in_run = 0 }
    END { end_job(); if (!workflow_bad) printf "%s", all }
  ' "$workflow" | sort -u)"
  while IFS= read -r member; do
    name="$(awk '
      /^\[/ { in_package = ($0 == "[package]"); next }
      in_package && /^name[[:space:]]*=[[:space:]]*"[^"]*"[[:space:]]*$/ {
        sub(/^name[[:space:]]*=[[:space:]]*"/, ""); sub(/"[[:space:]]*$/, ""); print; exit
      }
    ' "$root/$member/Cargo.toml" 2>/dev/null)"
    if [[ -z "$name" ]]; then
      printf 'unreadable: %s\n' "$member"
    elif ! member_is_test_exempt "$name" && ! grep -qxF "$name" <<<"$tested"; then
      printf '%s\n' "$name"
    fi
  done < <(awk '
    /^members[[:space:]]*=[[:space:]]*\[[[:space:]]*$/ { in_members = 1; next }
    /^members[[:space:]]*=/ { exit }
    in_members && /^[[:space:]]*\]/ { exit }
    in_members {
      line = $0
      sub(/^[[:space:]]*/, "", line); sub(/[[:space:]]*,?[[:space:]]*$/, "", line)
      if (line ~ /^"[^"*?\[]+"$/) { print substr(line, 2, length(line) - 2); read++ }
      else if (line != "") print line
    }
    END { if (!read) print "members" }
  ' "$root/Cargo.toml")
}
# Members no `test-*` job runs, each with the reason.
member_is_test_exempt() {
  case "$1" in
    # The corpus-diff job, which is not a `test-*` job and runs on every pull
    # request, runs this crate's tests through tools/ci/project-corpus-gate.sh.
    borzoi-corpus-diff) return 0 ;;
    *) return 1 ;;
  esac
}
assert_eq "every workspace member's tests run in a test job" "" \
  "$(untested_members "$repo_root" "$repo_root/.github/workflows/ci.yml")"
tc="$(mktemp -d)"
grep -vF 'cargo test -p borzoi-verdict --verbose' "$repo_root/.github/workflows/ci.yml" > "$tc/no-verdict.yml"
assert_eq "a member whose whole-package run is gone is reported" "borzoi-verdict" \
  "$(untested_members "$repo_root" "$tc/no-verdict.yml")"
grep -vF 'cargo test -p borzoi-oracle-harness --verbose' "$repo_root/.github/workflows/ci.yml" > "$tc/lint-only.yml"
assert_eq "a member run only by lint's --lib hostile:: is reported" "borzoi-oracle-harness" \
  "$(untested_members "$repo_root" "$tc/lint-only.yml")"

# The same check over a small workspace of members `a` (package pa) and `b/c`
# (package pc), so each shape of command is held to what it covers.
mkdir -p "$tc/ws/a" "$tc/ws/b/c"
printf '[workspace]\nmembers = [\n    "a",\n    "b/c",\n]\n' > "$tc/ws/Cargo.toml"
printf '[package]\nname = "pa"\n' > "$tc/ws/a/Cargo.toml"
printf '[lib]\nname = "x"\n\n[package]\nname = "pc"\n' > "$tc/ws/b/c/Cargo.toml"
ws_case() { # name expected workflow-text
  printf '%s\n' "$3" > "$tc/ws.yml"
  assert_eq "test coverage: $1" "$2" "$(untested_members "$tc/ws" "$tc/ws.yml" | tr '\n' ' ')"
}
job=$'jobs:\n  test-x:\n    steps:\n      - run: |\n'
ws_case "two packages in one command" "" "${job}"$'          nix develop --command cargo test -p pa --package pc --verbose'
ws_case "--package= and a profile" "" "${job}"$'          cargo test --package=pa -p pc --profile gate --locked'
ws_case "a run with --no-run counts for nothing" "pa pc " "${job}"$'          cargo test -p pa -p pc --no-run'
ws_case "a run with --lib counts for nothing" "pa " "${job}"$'          cargo test -p pa --lib\n          cargo test -p pc'
ws_case "a run with --test counts for nothing" "pa " "${job}"$'          cargo test -p pa --test all\n          cargo test -p pc'
ws_case "a run with a name filter counts for nothing" "pa " "${job}"$'          cargo test -p pa some_name\n          cargo test -p pc'
ws_case "a run with arguments after -- counts for nothing" "pa " "${job}"$'          cargo test -p pa -- --skip x\n          cargo test -p pc'
ws_case "a continued line is one command" "pa " "${job}"$'          cargo test -p pc \\\n            --test all\n          cargo test -p pc'
ws_case "a continued line reaches its package" "" "${job}"$'          cargo test -p pc \\\n            -p pa --verbose'
ws_case "a key after the steps ends the run block" "pa " \
  "${job}"$'          cargo test -p pc\n    env:\n      X: |\n          cargo test -p pa'
ws_case "a commented-out run counts for nothing" "pa " "${job}"$'          # cargo test -p pa\n          cargo test -p pc'
ws_case "a run in a job that is not test-* counts for nothing" "pa " \
  $'jobs:\n  lint:\n    steps:\n      - run: cargo test -p pa\n  test-x:\n    steps:\n      - run: cargo test -p pc'
ws_case "a run before && counts for nothing" "pa pc " "${job}"$'          cargo test -p pa && cargo test -p pc'
ws_case "a [lib] name is not the package's" "pc " "${job}"$'          cargo test -p x -p pa'
for flag in --verbose -v --locked --frozen --offline --all-features --release --no-fail-fast --quiet -q \
  '--features x' '-F x' --features=x '--profile gate' --profile=gate; do
  ws_case "a run with $flag counts" "" "${job}"$'          cargo test -p pa -p pc '"$flag"
done
ws_case "nix develop -c is a prefix" "" "${job}"$'          nix develop -c cargo test -p pa -p pc'
ws_case "a run behind || counts for nothing" "pa " "${job}"$'          cargo test -p pa || true\n      - run: cargo test -p pc'
ws_case "a run into a pipe counts for nothing" "pa " "${job}"$'          cargo test -p pa | tee log\n      - run: cargo test -p pc'
ws_case "a run before ; counts for nothing" "pa " "${job}"$'          cargo test -p pa; echo done\n      - run: cargo test -p pc'
ws_case "a negated run counts for nothing" "pa " "${job}"$'          ! cargo test -p pa\n      - run: cargo test -p pc'
ws_case "a redirected run counts for nothing" "pa " "${job}"$'          cargo test -p pa > log\n      - run: cargo test -p pc'
ws_case "a run after && counts for nothing" "pa pc " "${job}"$'          cd x && cargo test -p pa -p pc'
ws_case "a job named *test-* is not a test job" "pa pc " \
  $'jobs:\n  pretest-x:\n    steps:\n      - run: cargo test -p pa -p pc'
gated=$'jobs:\n  test-x:\n    steps:\n      - name: Check gate\n        id: gate\n        run: ./gate.sh\n'
ws_case "a step under the gate counts" "" \
  "${gated}"$'      - name: t\n        if: steps.gate.outputs.run == \'true\'\n        run: |\n          cargo test -p pa -p pc'
ws_case "a step under the uncancelled gate counts" "" \
  "${gated}"$'      - name: t\n        if: ${{ !cancelled() && steps.gate.outputs.run == \'true\' }}\n        run: cargo test -p pa -p pc'
run_gated=$'        if: steps.gate.outputs.run == \'true\'\n        run: cargo test -p pa -p pc'
ws_case "a step under a gate its job does not have counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    steps:\n      - name: t\n'"$run_gated"
ws_case "a step before its gate counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    steps:\n      - name: t\n'"$run_gated"$'\n      - id: gate\n        run: ./gate.sh'
ws_case "a step that is its own gate counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    steps:\n      - id: gate\n'"$run_gated"
ws_case "a step under another job's gate counts for nothing" "pa pc " \
  "${gated}"$'  test-y:\n    steps:\n      - name: t\n'"$run_gated"
ws_case "a step under another if counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - name: t\n        if: false\n        run: cargo test -p pa\n      - run: cargo test -p pc'
ws_case "a step whose if follows its run counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - run: cargo test -p pa\n        if: false\n      - run: cargo test -p pc'
ws_case "a job with an if counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    if: false\n    steps:\n      - run: cargo test -p pa -p pc'
ws_case "a step that may fail counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - continue-on-error: true\n        run: cargo test -p pa\n      - run: cargo test -p pc'
ws_case "a folded block counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    steps:\n      - run: >-\n          cargo test -p pa -p pc\n          --lib'
ws_case "a step name counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - name: cargo test -p pa\n        run: cargo test -p pc'
ws_case "an env value counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - env:\n          NOTE: cargo test -p pa\n        run: cargo test -p pc'
ws_case "a here-document counts for nothing" "pa pc " \
  "${job}"$'          cat <<X\n          cargo test -p pa -p pc\n          X'
ws_case "a run block ends at the next key" "pa " \
  "${job}"$'          cargo test -p pc\n        env:\n          X: |\n            cargo test -p pa'
ws_case "a run inside an if counts for nothing" "pa " \
  "${job}"$'          if [ -n "$X" ]; then\n          cargo test -p pa\n          fi\n      - run: cargo test -p pc'
ws_case "a run inside a function counts for nothing" "pa " \
  "${job}"$'          f() (\n          cargo test -p pa\n          )\n      - run: cargo test -p pc'
ws_case "a run after exit counts for nothing" "pa " \
  "${job}"$'          exit 0\n          cargo test -p pa\n      - run: cargo test -p pc'
ws_case "a run after set +e counts for nothing" "pa " \
  "${job}"$'          set +e\n          cargo test -p pa\n      - run: cargo test -p pc'
for line in '[ -n "$X" ] || exit 0' 'command -v nix >/dev/null || exit 0' 'exec true' 'true ||' '. ./x.sh' \
  'cargo test -p pc || exit 0' 'cargo test -p pc ||' 'echo hello' 'cargo build'; do
  ws_case "a run after the line '$line' counts for nothing" "pa pc " \
    "${job}"$'          '"$line"$'\n          cargo test -p pa -p pc'
done
ws_case "a run after a comment and a blank line counts" "" \
  "${job}"$'          # exit 0, "quoted"\n\n          cargo test -p pa -p pc'
ws_case "a step with its own shell counts for nothing" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - shell: bash {0}\n        run: cargo test -p pa\n      - run: cargo test -p pc'
ws_case "a job with defaults counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    defaults:\n      run:\n        shell: bash {0}\n    steps:\n      - run: cargo test -p pa -p pc'
ws_case "a workflow with defaults counts for nothing" "pa pc " \
  $'defaults:\n  run:\n    shell: bash {0}\njobs:\n  test-x:\n    steps:\n      - run: cargo test -p pa -p pc'
ws_case "a job that may fail counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    continue-on-error: true\n    steps:\n      - run: cargo test -p pa -p pc'
ws_case "a job whose if follows its steps counts for nothing" "pa pc " \
  $'jobs:\n  test-x:\n    steps:\n      - run: cargo test -p pa\n      - run: cargo test -p pc\n    if: false'
ws_case "a commented job header starts a job" "pa " \
  $'jobs:\n  test-x:\n    steps:\n      - run: cargo test -p pc\n  manual: # by hand\n    steps:\n      - run: cargo test -p pa'
printf '[workspace]\nmembers = [\n    "a",\n  ]\n\n[x]\nmembers = [\n    "b/c",\n]\n' > "$tc/ws/Cargo.toml"
ws_case "the member list ends at an indented bracket" "" "${job}"$'          cargo test -p pa'
printf '[workspace]\nmembers = ["a", "b/c"]\n' > "$tc/ws/Cargo.toml"
ws_case "a one-line member list is unreadable" "unreadable: members " "${job}"$'          cargo test -p pa -p pc'
printf '[workspace]\nmembers = [\n]\n' > "$tc/ws/Cargo.toml"
ws_case "an empty member list is unreadable" "unreadable: members " "${job}"$'          cargo test -p pa -p pc'
printf '[workspace]\nmembers = [\n    "a",\n    "b/c",\n]\n' > "$tc/ws/Cargo.toml"
printf '[package]\nname = "borzoi-corpus-diff"\n' > "$tc/ws/b/c/Cargo.toml"
ws_case "an exempt member needs no run" "" "${job}"$'          cargo test -p pa'
printf '[workspace]\nmembers = [\n    "a",\n    "crates/*",\n]\n' > "$tc/ws/Cargo.toml"
ws_case "a glob member is unreadable" 'unreadable: "crates/*" ' "${job}"$'          cargo test -p pa'
printf '[workspace]\nmembers = [\n    "a",\n    "nowhere",\n]\n' > "$tc/ws/Cargo.toml"
ws_case "a member with no manifest is unreadable" 'unreadable: nowhere ' "${job}"$'          cargo test -p pa'

# --- required-check aggregate coverage --------------------------------------
# Branch protection keys off `all-required-checks-complete`, so every test job
# must feed that aggregate. Derive both sets from the workflow instead of
# maintaining another hand-written list in this test.
workflow="$repo_root/.github/workflows/ci.yml"
declared_test_jobs="$(sed -n 's/^  \(test-[a-z0-9-]*\):$/\1/p' "$workflow" | sort | tr '\n' ' ')"
aggregated_test_jobs="$(awk '
  /^  all-required-checks-complete:$/ { aggregate = 1; next }
  aggregate && /^      - test-[a-z0-9-]*$/ {
    sub(/^      - /, "")
    print
  }
' "$workflow" | sort | tr '\n' ' ')"
assert_eq "required aggregate includes every test job" \
  "$declared_test_jobs" "$aggregated_test_jobs"

stats_workflow="$repo_root/.github/workflows/stats.yml"
deploy_main_ref="$(awk '
  /^  deploy:$/ { deploy = 1; next }
  deploy && /^          ref: main$/ { print "current-main" }
' "$stats_workflow")"
assert_eq "dashboard deploy checks out current main" "current-main" "$deploy_main_ref"

echo
if [[ $fails -eq 0 ]]; then
  echo "all detect-changes tests passed"
else
  echo "$fails detect-changes test(s) failed"
  exit 1
fi
