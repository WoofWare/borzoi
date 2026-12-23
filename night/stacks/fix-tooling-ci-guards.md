# Fix what the review found in `tooling-ci-guards`

Stack `fix-tooling-ci-guards`. Branch: `claude/night/fix-tooling-ci-guards`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/tooling-ci-guards.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/tooling-ci-guards` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/tooling-ci-guards
    git switch -c claude/night/fix-tooling-ci-guards FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of tooling-ci-guards`, so the coordinator knows you have finished.

## 1. The test for the fixture store's .editorconfig exemption loops over the exemption list itself, so it passes when the exemption is removed

R3: a test checks less than it claims. In `60ba830d9`, at `crates/oracle-harness/src/fixture_store/tests.rs:624`.

**What goes wrong.** Set `NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE` to `&[]`, or drop only `.editorconfig` from it. `FixtureStore::open` then refuses `$HOME/.cache/borzoi/fixtures` for any developer with `~/.editorconfig`, which is the case the exemption exists for. `a_root_below_an_editorconfig_opens` runs its body zero times (or only for `.globalconfig`) and still passes. No other test covers this: `a_root_below_a_searched_name_is_refused` plants only `global.json`, and temp_root's tests never read the exemption list. The commit message says this test "holds the store's exemption". It holds only the filter in `open`, not the names being exempted.

**Evidence.** tests.rs:623-629: `fn a_root_below_an_editorconfig_opens() { for name in temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE { ... fs::write(dir.path().join(name), "") ... FixtureStore::open(&dir.path().join("store"), DAY); } }`. The list is temp_root.rs:122: `pub const NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE: &[&str] = &[".editorconfig", ".globalconfig"];`. `open` (fixture_store.rs:137-142) filters SEARCHED_NAMES by that same constant.

**Suggested fix.** Loop over the literals instead: `for name in [".editorconfig", ".globalconfig"]`, as temp_root's `a_parse_configuration_or_an_sdk_config_above_is_found` already does.

**Second reader.** Traced, and I could not refute it. The only uses of NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE are its definition (temp_root.rs:122), the filter in FixtureStore::open (fixture_store.rs:139), a doc link, and this test's loop (tests.rs:624). With the list set to &[], the loop body never runs and the test passes, while open would then panic for a root below .editorconfig. With only .editorconfig dropped, the test exercises .globalconfig alone and still passes. No other test covers it. a_root_below_a_searched_name_is_refused plants only global.json. temp_root's a_parse_configuration_or_an_sdk_config_above_is_found uses literals, but it calls check(), which ignores the exemption. shared() would fail only on a machine that really has ~/.editorconfig. The test's name and doc comment say an .editorconfig does not refuse the store, and the commit message says the test 'holds the store's exemption'. AGENTS.md counts a harness as wrong if it can pass while the property it names fails, so the tooling scope rule does not excuse this. The test does catch removal of the filter in open.

## 2. The coverage check counts a cargo test line that an earlier `… || exit 0` can keep from running

R3: a test checks less than it claims. In `2666417d9`, at `tools/ci/detect-changes.test.sh:382`.

**What goes wrong.** A `test-x` job has a step `run: |` holding two lines: `[ -n "$X" ] || exit 0`, then `cargo test -p borzoi-verdict`. When X is empty the step exits 0 before the tests, so no job runs borzoi-verdict's tests and CI is green. The check reports nothing. I ran the function from the commit on this shape. With `exit 0` as the first line it reports borzoi-verdict. With `[ -n "$X" ] || exit 0`, `command -v nix >/dev/null || exit 0` or `exec true` it reports nothing. It should report the member, because the comment says the step's block has "no line that could keep a later line from running or failing the step" and that any other shape counts for nothing.

**Evidence.** Line 382 tests only the first word: `if (w[j] ~ /^(if|then|...|exit|return)$/ ||`. Line 383 adds `()`, `<<` and `set +`. A line starting with `[`, `command` or `exec` falls through to `if (w[j] != "cargo" || w[j + 1] != "test") return`, which leaves `step_bad` unset, so the later cargo line is counted. The comment making the wider claim is at lines 353-356. The only test case for this has `exit 0` as its own line. No step in today's ci.yml has this shape, so the real tree is unaffected.

**Suggested fix.** Decline more: set `step_bad` when `exit`, `return` or `exec` appears as a word anywhere in a line of the block, and add the `|| exit 0` case. Otherwise narrow the comment to say that only a line led by one of those words is refused.

**Second reader.** I extracted untested_members from the script and ran it alone. With `exit 0` as its own line, the member is reported. With `[ -n "$X" ] || exit 0` or `exec true` before `cargo test -p pa`, nothing is reported. line_of_run tests only the first word of a line, and a line led by `[` returns without setting step_bad. No other check catches this. The commit message does say only 'no line led by' exit or return. But the code comment says the block has 'no line that could keep a later line from running', and that any other shape counts for nothing. AGENTS.md calls a harness wrong if it can pass while the property it names fails. No step in today's ci.yml has this shape, so only the guard for future crates is affected.

## 3. The coverage check counts a step whose gate step does not exist, and two cases pin that as covered

R3: a test checks less than it claims. In `2666417d9`, at `tools/ci/detect-changes.test.sh:517`.

**What goes wrong.** A new crate's job is `test-x: steps: - name: t / if: steps.gate.outputs.run == 'true' / run: cargo test -p pa -p pc`, with no step whose id is `gate`. In GitHub Actions `steps.gate.outputs.run` is then empty, so the step is always skipped and the job is green without running a test. The check accepts both packages as tested. It should report them, because the comment says a run counts only where its failure fails the job, and only under the change gate's `if:`.

**Evidence.** Line 369 compares only the text of the `if:`: `step_if == "" || step_if == gate || step_if == gate_uncancelled`. Nothing in the awk program looks for `id: gate`; searching the whole script finds no such string. The cases at lines 517 and 519, "a step under the gate counts" and "a step under the uncancelled gate counts", use workflows with exactly this shape and expect the empty string, meaning everything is covered. The commit's "Left out" paragraph does not mention it. Every gated job in today's ci.yml has its gate step.

**Suggested fix.** Count a gated step only when the same job has already had an `id: gate` step, and add that step to the two cases. Otherwise say in the comment that whether the gate step exists, and opens for the crate, is not checked.

**Second reader.** I ran the function on a `test-x` job whose only step has `if: steps.gate.outputs.run == 'true'` and no step with `id: gate`. It reports nothing. The awk program compares only the text of the `if:` and never looks for `id: gate`. No other check in the script or the repo does either, and actionlint is not used. GitHub evaluates an output of a missing step as empty, so the step is skipped and the job is green with no test run. The assertion 'every workspace member's tests run in a test job' then passes while it is false. The two gate cases use exactly this shape and expect full coverage. The commit's 'Left out' paragraph does not mention it. Every gated test job in today's ci.yml has a gate step, so this is a gap for future jobs only.

## 4. fixture_store's module documentation still says the store refuses every root with a file MSBuild would read above it

R4: tidiness. In `60ba830d9`, at `crates/oracle-harness/src/fixture_store.rs:54`.

**What goes wrong.** With `~/.editorconfig` present, `FixtureStore::open($HOME/.cache/borzoi/fixtures)` now succeeds. The module documentation says such a root is refused: the store "must have no file in or above it that the .NET host, MSBuild or NuGet would read: `FixtureStore::open` refuses such a root". The same commit lists `.editorconfig` and `.globalconfig` as files the SDK's MSBuild targets read above a project, and exempts both here. It updated `open`'s own doc comment but not this paragraph.

**Evidence.** fixture_store.rs:54-57: "Like the temporary directory ([`crate::temp_root`]), it must have no file in or above it that the .NET host, MSBuild or NuGet would read: [`FixtureStore::open`] refuses such a root." Lines 137-142 of the same file filter out NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE before the check.

**Suggested fix.** Narrow the sentence to name the exemption, e.g. "it must have no `temp_root::SEARCHED_NAMES` entry in or above it, but for `temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE`".

**Second reader.** The module doc (fixture_store.rs:54-57) still says that, like the temporary directory, the store must have no file in or above it that the .NET host, MSBuild or NuGet would read, and that open refuses such a root. After this commit open filters out .editorconfig and .globalconfig. The same commit lists those two in SEARCHED_NAMES as read by the SDK's Roslyn targets, which MSBuild runs, and the temporary directory check does refuse them. So both the comparison with the temporary directory and the 'refuses such a root' claim are now false. open's own doc comment states the exemption, but the module paragraph was not updated. One could argue that no SDK build reads the store's fixtures, so nothing 'would read' the file, but the paragraph does not say that. Documentation only.

## 5. AGENTS.md and the new test's doc comment claim every name the evaluator probes above a tree is listed, but names a project's own expression supplies are not

R4: tidiness. In `60ba830d9`, at `crates/oracle-harness/AGENTS.md:121`.

**What goes wrong.** Take a project holding `$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), marker.txt))`. The evaluator probes `marker.txt` in every directory above it, and `marker.txt` is not in SEARCHED_NAMES. The `PROJECT` constant in the same read_set.rs is such a project. The consequence is real for a sibling test: with TMPDIR=/tmp and a stray `/tmp/marker.props`, `file_above_normalises_the_starting_directory_before_walking` gets "/tmp" where it asserts "", while `temp_root_holds_no_searched_file` passes and names nothing. AGENTS.md says the list "holds every name `borzoi-msbuild`'s evaluator probes above a project's tree", and that the new test checks this. The test evaluates one project under two SDK layouts, with no such expression in the project itself. temp_root's module documentation already states the narrower, true claim ("above two fixture projects' trees").

**Evidence.** AGENTS.md:121-123: "The list holds every name `borzoi-msbuild`'s evaluator probes above a project's tree, which `every_name_probed_above_the_tree_is_a_searched_name` checks". The test's doc in read_set.rs opens "Every file name the evaluator probes in a directory above a project's own tree is one `borzoi_oracle_harness::temp_root` checks". The `PROJECT` constant in read_set.rs has `<MarkerDir>$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), marker.txt))</MarkerDir>`. `get_directory_name_of_file_above` in properties/mod.rs probes `dir.join(file_path)` at each level up to the root, for whatever name it is given.

**Suggested fix.** Narrow both sentences to what the test shows: the names the evaluator probes above the test's two fixture projects, and not a name a project's own `GetDirectoryNameOfFileAbove` or `GetPathOfFileAbove` call supplies.

**Second reader.** AGENTS.md:121-123 says without qualification that the list holds every name the evaluator probes above a project's tree, and that the test checks this. The test's doc comment opens with the same universal claim. get_directory_name_of_file_above (properties/mod.rs:1080) probes dir.join(file) at every level up to the root, for any relative name the project supplies, through the Observer. The PROJECT constant in read_set.rs:109 does this with marker.txt, which is not in SEARCHED_NAMES. The new test evaluates one project body under two SDK layouts, with no such call in the project itself, so it cannot support the universal claim. The sibling scenario also follows: with TMPDIR=/tmp and a stray /tmp/marker.props, file_above_normalises_the_starting_directory_before_walking walks up from <tmp>/a, finds /tmp/marker.props and returns '/tmp' where it asserts ''. The sentinel does not name that file. AGENTS.md does list 'names beyond the list (#1441)' as not claimed, and temp_root's module doc has the correct narrower wording ('above two fixture projects' trees'). Neither makes the AGENTS.md sentence or the test's opening sentence true. The stray file is contrived and the fix is wording only, so this is hygiene.

## 6. The routing guard's comment still says corpus-diff's tests are not run in CI

R4: tidiness. In `2666417d9`, at `tools/ci/detect-changes.test.sh:319`.

**What goes wrong.** A reader of the routing guard is told that the exemption is for "crates whose tests are intentionally not run in CI". Two lines later, the comment on the only exempt crate says the corpus-diff job runs its tests on every pull request. The ticket asked for this exemption comment to be corrected, and the commit message says it now agrees with the new check. Only the second half was changed.

**Evidence.** Lines 319-320: `# crates/* dirs and assert each maps to at least one filter, with an explicit` / `# exemption for crates whose tests are intentionally not run in CI.` Lines 322-324: `# corpus-diff: no change filter gates it, because the corpus-diff job, which` / `# runs its tests through tools/ci/project-corpus-gate.sh, runs on every pull` / `# request.` The `corpus-diff-tests` step of project-corpus-gate.sh runs `cargo test -p borzoi-corpus-diff`.

**Suggested fix.** Change line 320 to "exemption for crates whose tests run in a job that no change filter gates".

**Second reader.** Lines 319-320 still say the exemption is for 'crates whose tests are intentionally not run in CI'. The next comment says the corpus-diff job runs that crate's tests on every pull request, and corpus-diff is the only exempt crate. project-corpus-gate.sh line 81 does run `cargo test -p borzoi-corpus-diff`. The commit's diff replaced only the three lines about corpus-diff, although the ticket asked for the exemption comment to be corrected and the message says it was. It is a wrong comment with no effect on behaviour.

## 7. The commit message names the wrong last commit for its shadow replay

R4: tidiness. In `999e1b18e`, at `tools/ci/detect-changes.sh:145`.

**What goes wrong.** The message says the replay covers "the 100 first-parent commits of main ending at 6d7b573" and lists the 34 commits whose jobs change. The last 100 first-parent commits of 6d7b573a1 include 6d7b573a1 and e38fd0a4b. Both change the table only by an msbuild row, so both lose jobs under the new selector, and neither is listed. The list does include 634e735 and ae01c13, which are the 101st and 103rd commits back from 6d7b573. The evidence for which jobs are dropped is therefore about a different window from the one named.

**Evidence.** I replayed the old and new selection read-only with the commit's own `classify` and `table-rows`. Ending at 6d7b573a1, 46 commits touch the table. Ending at e9e1c718b or 5475b5f90, the result is 47 touching, 54 selecting `workspace` before, 20 after and 34 differing, which are the message's figures. `git diff 6d7b573a1^ 6d7b573a1 -- <table>` adds only the `value_or_default_diff.rs` row, and e38fd0a4b adds only the `path_split_diff.rs` row. The conclusion, that only `workspace` is dropped, also holds in the window the message names.

**Suggested fix.** Change "ending at 6d7b573" to "ending at e9e1c718b" in the message or the pull request description.

**Second reader.** Git history confirms it. In the first-parent log of 6d7b573a1, 634e735 is commit 101 and ae01c13 is commit 103, so both listed commits fall outside the named window. 6d7b573a1 and e38fd0a4b are commits 1 and 2. Each changes only crates/msbuild files and one well-formed msbuild row, so each loses `workspace` under the new selector, yet neither is in the list. The named window has 46 commits touching the table, not 47. The window ending at e9e1c718b has 47 and contains both listed commits. I did not rerun the 54, 20 and 34 selection counts. Only the commit message is wrong; the selector and the conclusion that only `workspace` is dropped are unaffected.

