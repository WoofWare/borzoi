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
  for f in assembly astgen cst fcs generator lsp msbuild nuget sema sidecar stats workspace; do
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
assert_eq "print-wire routes to cst"  "$(expect cst)"           "$(classify 'crates/print-wire/src/read.rs')"
assert_eq "its document routes to cst" "$(expect cst)"          "$(classify 'docs/print-wire.md')"
assert_eq "syntax-wire routes to cst" "$(expect cst)"           "$(classify 'crates/syntax-wire/schemas/v11.txt')"
assert_eq "its document routes to cst too" "$(expect cst)"      "$(classify 'docs/syntax-wire.md')"
# Doggerel's tests live under cst. Each path gets its own classification even
# when a diff also changes the parser, the oracle or the workspace.
for path in crates/generator/src/wire.rs crates/generator/command/src/disk.rs \
            docs/generator-manifest.md docs/generator-protocol.md \
            crates/cst/tests/all/generator/command.rs \
            crates/cst/tests/manifests/hostile/generate_{command,step}.txt; do
  assert_eq "$path is generator only" "$(expect generator)" "$(classify "$path")"
  assert_eq "$path beside a parser change" "$(expect generator cst)" \
    "$(classify "$path"$'\ncrates/cst/src/parser/mod.rs')"
done
for path in crates/generator/command/msbuild/WoofWare.Doggerel.targets \
            crates/generator/package/WoofWare.Doggerel.csproj; do
  assert_eq "$path routes to msbuild too" "$(expect generator msbuild)" "$(classify "$path")"
done
assert_eq "a generator test beside a workspace change" "$(expect generator workspace)" \
  "$(classify $'Cargo.lock\ncrates/cst/tests/all/generator/run.rs')"
assert_eq "a generator change beside an oracle change" "$(expect generator fcs)" \
  "$(classify $'crates/generator/src/lib.rs\ntools/fcs-dump/Program.fs')"
assert_eq "a sibling of the generator tests" "$(expect cst)" "$(classify 'crates/cst/tests/all/generator_extra.rs')"
assert_eq "an unrelated census" "$(expect cst)" "$(classify 'crates/cst/tests/manifests/hostile/generate_other.txt')"
assert_eq "a sibling of the generator crate" "$(expect)" "$(classify 'crates/generator-extra/src/lib.rs')"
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
assert_eq "msbuild-condition-oracle" "$(expect assembly msbuild)" "$(classify 'tools/msbuild-condition-oracle/Program.fs')"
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
trap 'rm -rf "$repo" "${fp:-}" "${ht:-}" "${broken_git:-}"' EXIT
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
everything="$(expect cst generator msbuild assembly lsp sema nuget astgen stats fcs sidecar workspace)"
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
# Edit the table in place. `sed -i` takes different arguments in GNU's and
# macOS's sed, and only GNU's reads `\t`, so scripts hold real tabs.
edit_table() { # sed-script
  local edited
  edited="$(sed "$1" "$table")"
  printf '%s\n' "$edited" > "$table"
}

ht_case "an added nuget row selects nuget's filters" "$(expect lsp msbuild nuget)" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'
ht_case "a generator row selects only generator" "$(expect generator)" \
  add_row $'crates/cst/tests/all/generator/step.rs\tdraws\tname'
ht_case "moving a row into generator selects both owners" "$(expect cst generator)" \
  edit_table 's|^crates/cst/tests/all/a_sweep.rs|crates/cst/tests/all/generator/step.rs|'
ht_event merge_group GITHUB_MERGE_GROUP_BASE_SHA "a merge-queue diff reads the table too" "$(expect lsp msbuild nuget)" \
  add_row $'crates/nuget/tests/all/new_sweep.rs\tpending\t2'
ht_case "an edited row selects its path's filter" "$(expect cst)" \
  edit_table $'s/\tpending\t3$/\tpending\t2/'
ht_case "a moved row selects the old and the new path's filters" "$(expect cst sema)" \
  edit_table 's|^crates/cst/tests/all/a_sweep.rs|crates/sema/tests/all/a_sweep.rs|'
ht_case "a removed row selects its path's filter" "$(expect cst)" \
  edit_table '/^crates\/cst/d'
ht_case "a row for a workspace crate selects workspace" "$(expect workspace)" \
  add_row $'crates/spawn/src/a_sweep.rs\tpending\t2'
everything_but_none="$(expect workspace)"
ht_case "an edited comment is the table itself" "$everything_but_none" \
  edit_table 's/^# the header$/# a header/'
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
# exemption for crates whose tests are intentionally not run in CI.
repo_root="$(cd "$here/../.." && pwd)"
# corpus-diff: its whole-project name-resolution diffs need restored real
# projects (the manual resolve_real_project_diff flow); the crate is
# compile-checked by the lint job's `clippy --all-targets`, but has no test job.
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
