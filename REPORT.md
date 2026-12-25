# Port of #1128: report, round 4 (the second review's three findings)

**Outcome: pushed. All three findings are fixed, and every requested check passes (see "Checks"). Codex hasn't reviewed this round; that is the coordinator's.**

## Commit

- Branch `claude/uncertain-file-is-not-entered-1128`, force-pushed with a lease over `a4e73fb`.
- Commit `04c06a6ff3a6143781a1db3c24c0c616124549b5`, one commit on top of `origin/main` `a143e354ddf273ecf9ac191cb14035c14333f3bd`.
- Started, as asked, from the coordinator's `c8def4c`, the parent of `refs/reviews/claude/uncertain-file-is-not-entered-1128/2`. `git range-diff` shows it is identical to my `a4e73fb` rebased.
- I amended it, so the author line is still the coordinator's. The amend was made here, so it may not carry the coordinator's signature.
- The message is updated for the three fixes. It ends with the `Co-Authored-By: Claude Opus 5.6` line and has no `Claude-Session` line.
- No conflicts.

## 1. A possible override is said to be possible (P2, `evaluator.rs:806`)

**The new state, in `borzoi-msbuild`.** A file the walk doesn't enter no longer puts every global on `locally_overridable_properties`.

- That set again names only what a document's `TreatAsLocalProperty` holds.
- The first such file is published instead as a new field, `ParsedProject::opt_outs_undecided_by: Option<PathBuf>`. It is recorded only where the evaluation had a global the document could opt out, and only where `MSBUILDIGNORETREATASLOCALPROPERTY` is unset, as `opt_out_globals` does.
- The `locally_overridable_properties` doc paragraph that round 3 added is removed; the new field's doc says a consumer must take it as a possible yes.
- `directory_build.rs`'s list of `State` fields names the new one among the over-approximations.

**The new state, in the LSP.** It carries the reason as a value, not as text rebuilt from other fields:

- `project_deferral::SeedOverride` has three variants:
  - `OptsOut`: a document names `TargetFramework`;
  - `UnexpandedOptOut { attribute }`: an attribute the walk couldn't expand, which is `reseed_outcome`'s existing `$(` branch;
  - `UnreadFile { file }`: `opt_outs_undecided_by`.
- `tfm_policy::ReseedOutcome::Overridable(SeedOverride)` carries it.
- So do `ServedBuild::Discarded { not_an_inner_build: Option<SeedOverride> }` and `EvaluatedProject::not_an_inner_build`.
- `ProjectEvaluation::Evaluated { not_an_inner_build: Option<&SeedOverride> }` holds it at the end. `outer_build_cause` phrases each variant (`seed_override_text`).
- Every decline is the same as before: only the reason changed, and `.is_some()` replaced the bool at the four places it decided anything (three in `workspace.rs`'s node and reference logic, and `tfm_untrusted`).

**The text the user sees, pinned word for word** by `project_deferral::tests::each_cause_of_an_evaluation_that_is_no_inner_build_is_said_as_known`:

| Cause | Text |
|---|---|
| A real opt-out (unchanged from `main`) | this project opts `TargetFramework` out of the build globals (`TreatAsLocalProperty`), so it overwrites the target framework I select and no evaluation of it is the build that actually runs |
| An undecided one: an attribute the walk couldn't expand | this project's `TreatAsLocalProperty` holds `$(optouts)`, which I could not expand and which may name `TargetFramework`, so it may overwrite the target framework I select, and I don't know that any evaluation of it is the build that actually runs |
| A file not read | I didn't read `/w/i.props` (a parse configuration may have MSBuild skip some of it), and a file it imports may opt `TargetFramework` out of the build globals and overwrite the target framework I select, so I don't know that any evaluation of this project is the build that actually runs |

Other tests:

- `workspace::tests::a_seeded_pass_with_a_file_it_does_not_enter_is_not_served_as_its_seed` (Codex's round-1 repro) now also asserts that the workspace serves `SeedOverride::UnreadFile` naming `i.props`.
- `served_build_decides_every_reachable_point` runs every outcome, each cause included, and checks that the cause served is the one that decided.

**`GlobalOptOutUndecided` on `main`: partly fixed.** One state didn't fix both cases, and I kept to the message, as asked:

- **Fixed:** the `$(` entry (an attribute the walk couldn't expand) had its own branch in `reseed_outcome` already. It now says "may".
- **Not fixed:** an attribute the walk *did* expand to `TargetFramework`, in a file whose entry is in doubt (`opt_out_globals`'s `is_read && !is_reached`), still reads as `OptsOut`, "opts … out … so it overwrites".
  - The walk puts those names in `locally_overridable_properties` beside the decided ones, so the LSP can't tell them apart without guessing.
  - The fix would be to split decided from undecided names in the evaluator, which changes `treat_as_local_diff`'s reading too.
  - I haven't built an example that reaches this path. An undecided import gate (round 3's `'É' == 'é'`) hides the file entirely, so it never gets to `opt_out_globals`. The path is whatever enters a root whose reach `rejection::reach_is_certain` doubts, such as the fallback walks `directory_build.rs` describes.
- **Also unchanged:** the real opt-out's own text still says "overwrites" when the document only opts out and may never write.

## 2. The grid exercises the seeded build (P2, `parse_configuration_served_diff.rs:276`)

Each of the 16 cells now also builds the project as the inner build of the first framework it declares, `net11.0`, independently of what the LSP serves. It uses the workspace's `build_properties()` plus `-p:TargetFramework=net11.0`. It asserts what the nested file does there (`Nested::shows_in`):

- opt-out: `TargetFramework` ends at `net10.0`;
- property: `NESTED` is defined;
- item: `Nested.fs` is compiled;
- SDK: `TRACE` is defined. An SDK-less project defines nothing.

Every cell also asserts that the configured-away `<ext:PropertyGroup>`'s `WRONG` define is absent. The decline pin (`Untrusted`, no defines, no fold) and the comparison against the served build stay as they were.

**A cell fails when its nested file has no effect in the real build.** With `nested.props` written as `<Project />`, all 16 cells failed, each with "MSBuild's inner build shows nothing of the nested …". I then restored the file.

## 3. Each cell holds its own `TempDir` (P3, `parse_configuration_served_diff.rs:108`)

`write_cell` now makes a `tempfile::TempDir` and returns its guard, which `cell` holds until it returns. The clock-named `scratch_dir` and the `remove_dir_all` are gone.

`crates/msbuild/tests/all/parse_configuration_diff.rs` already held a `tempfile::TempDir` in each cell's tree (`_tmp`), so it needed no change.

## Checks (head `04c06a6`)

All ran through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. Logs are in the session scratchpad (`run4/`).

The first background run was stopped at its 30-minute limit during `cargo test -p borzoi`, after fmt and the msbuild tests had passed. I ran the remaining steps again from `cargo test -p borzoi` on the same head.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo test -p borzoi-msbuild -- --nocapture` | pass: 2109 passed, 0 failed, 45 ignored (1540 s). The metadata grid printed `6728 orders exact, 664 projects MSBuild rejects`, and xml:space printed `465 loaded by MSBuild, 760 values committed`, both unchanged |
| `cargo test -p borzoi` | pass: 1940 passed, 0 failed, 32 ignored (975 s) |
| `cargo test -p borzoi-corpus-diff --lib` | pass: 103 passed, 1 ignored |
| `cargo test -p borzoi-oracle-harness --lib` | pass: 255 passed, 4 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi -p borzoi-corpus-diff -p borzoi-oracle-harness` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | pass |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | pass (1044 s). Steps: msbuild-corpus, sdk-chain-attribution, hostile-text-soak, element-contents-soak, definitions-soak, lsp-parser-corpus, path-equal-buffers, xml-doc-shipped, xml-doc-source, inheritdoc. I ran the msbuild sweeps too, since the evaluator now publishes the undecided state on a field of its own |

No manifest moved, and `git status` was clean after the run.

## Mutations

The script is in the scratchpad (`mut4.sh`). Each mutation was put in, run, and then restored, and `git status` was clean after each. Each ran:

- the msbuild lib tests matching `rejection`, and `import_group_with_unknown_child`;
- msbuild's `parse_configuration_diff::` and `treat_as_local_diff::`;
- the LSP unit tests: `project_deferral`, `served_build`, and this change's three;
- the LSP's `parse_configuration_served_diff::`.

The script passed two filters to one `cargo test` for the msbuild integration step, which cargo refuses. So I ran that step again by hand, one filter at a time, for (a) and (c), the two mutations on the msbuild side.

| Mutation | Caught by |
|---|---|
| (a) The not-entered branch is disabled (`if false && …`): `main`'s behaviour | 4 msbuild unit tests; `parse_configuration_diff`; `fsproj_diagnostics::…says_why_it_was_not_read`; `workspace::…a_seeded_pass_with_a_file_it_does_not_enter…`; `parse_configuration_served_diff`. `treat_as_local_diff` passes |
| (c) `leave_opt_outs_undecided` is not called (no `opt_outs_undecided_by`) | `a_file_the_walk_does_not_enter_leaves_every_globals_opt_out_undecided`; `workspace::…a_seeded_pass_with_a_file_it_does_not_enter…`; `parse_configuration_served_diff`. `parse_configuration_diff` and `treat_as_local_diff` pass, as both grade the walk and not what is served |
| (e) `reseed_outcome` ignores `opt_outs_undecided_by` | `workspace::…a_seeded_pass_with_a_file_it_does_not_enter…`; `parse_configuration_served_diff` |
| (f) `reseed_outcome` gives `OptsOut` for an unread file (the decline kept, the reason wrong) | only `workspace::…a_seeded_pass_with_a_file_it_does_not_enter…`, which asserts the `UnreadFile` cause. The grid only pins the decline |
| (g) The deferral says the `OptsOut` text for an unread file | only `project_deferral::tests::each_cause_of_an_evaluation_that_is_no_inner_build_is_said_as_known` |
| Grid: `nested.props` written as `<Project />` (the nested file has no effect) | `parse_configuration_served_diff`, in all 16 cells ("MSBuild's inner build shows nothing of the nested …") |

Round 3's (b) (`first_skippable` stops at an unsure violation) and (d) (the skippable search first, for every file) were not rerun this round: their code didn't change. They were caught by `a_file_a_parse_configuration_may_skip_some_of_is_not_entered` and by the pass-count test (6 passes against 3).

## Not checked

- `bash tools/ci/project-corpus-gate.sh`.
- `MSBUILD_PARSE_CONFIG` placement in the LSP grid (as in round 3).
- The `is_read && !is_reached` opt-out's wording (see section 1).
- SDK 11.0.100-rc.1, a solution or traversal build (#2099), and macOS.

## Reviewer notes

1. **The split of decided from undecided opt-out names is the one piece left** of "make the reason true" for `main`'s `GlobalOptOutUndecided`. I have no concrete example of it (section 1).
2. **`SeedOverride` lives in `project_deferral`,** not `tfm_policy`, because `ProjectEvaluation` is public and carries it.
3. **`project_deferral/tests.rs`'s `evaluated_as` leaks its `ServedBuild` (`Box::leak`)** so that the `ProjectEvaluation` it returns can borrow the cause, as production's borrows the `EvaluatedProject`. This is test-only and leaks a few bytes for each call.
4. **The served-build grid still declines in every cell.** The seeded builds are what grade it now; the served-side comparisons are kept for when a cell commits.
