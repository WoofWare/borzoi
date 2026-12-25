# Port report: #1151 (runs of PackageReference Updates graded)

**Round 2 (after the coordinator's review) is first below; round 1's report follows unchanged, except that its commit `bf24a73` is superseded.**

## Round 2: the two review gaps

- Ported commit: `90c8842628ddf1c46a98c9e417650c9445e0ebf3` on `claude/runs-of-updates-graded-1151`. It starts from the coordinator's `90902c9b7` (its message and its `value()` comment fix), rebased onto `origin/main` at `a447db0` without conflict, then amended. It is one commit.
- Result: both gaps are closed and every check below passes. The new comparison of escaped spellings found no product fault: every claimed spelling matches MSBuild's in both evaluations, and the pinned manifest did not move.

### Gap 1: the hazard check on a captured `Include`

- **What changed:** new test `a_hazardous_identity_withdraws_the_package_set` (pure Rust, empty environment).
  - It covers the eight corners the deleted harness expected to decline: `WITHDRAWN_CORNERS = 6..14` in `corners()`. These are an `Update` spelt `./Alpha`, `Alpha%20`, `Alpha.`, `.\Alpha` or with a non-ASCII case, the repeated `Alpha;Alpha`, and plain `Update`s after `Include="./Alpha"` and `Include="Sub/../Alpha"`.
  - For each it asserts that the probe's `PackageReference` read is `tainted`. That flag is `!package_references_uncertain`, the flag the deleted harness checked.
  - It also asserts that each of those corners still holds a hazard identity or a repeated fragment, so an edit to `corners()` that shifts the range fails loudly rather than silently testing other cases.
- **The coordinator's mutation (delete the captured-Include arm of `has_hazard`) survives, and on today's `main` it is equivalent.**
  - `resolve_dependency_identity_sources` (`item_pass.rs`) calls `note_identity_outside_package_id_shape` on every identity of every `Include` and `Update` it resolves, whether a literal fragment or an `@(…)` item. That function marks the set uncertain, through the same `note_package_uncertain`, for any identity outside `is_package_id_shape`, the same predicate `has_hazard` uses.
  - The flag is cleared later only when no cause is left; the CPM pass removes only version causes.
  - So a hazardous `Include` has already withdrawn the set when it is captured. Checked: `<PackageReference Include="./Alpha" Version="1.0.0" />` alone, with no `Update`, gives `package_references_uncertain = true` with cause `UnevaluableIdentity { value: "./Alpha" }`.
  - The deleted harness checked only that flag, so it could not have caught this mutation on today's `main` either. Only the list of causes changes: one `UnevaluableIdentity` fewer.
- **What the new test does catch:**
  - Making `note_identity_outside_package_id_shape` a no-op alone: **survives**, because both arms of `has_hazard` still withdraw the set.
  - Making it a no-op **and** deleting the captured-Include arm: **caught**, by `a_hazardous_identity_withdraws_the_package_set` alone ("the walk does not withdraw the package set of" the `Include="./Alpha"` corner). The other four tests pass under that mutation, because the probe's `spelled_as_written` keeps the list `not exact`. So the new assertion watches the captured-Include guard where nothing else does.
  - The two guards are redundant with each other on `main`. A reviewer may want one removed, or an `equivalent.tsv`-style note; I did neither (product change, out of scope).

### Gap 2: escaped identities are compared

- **Oracle (`tools/msbuild-condition-oracle/Program.fs`):** the design-time `itemsMeta` now reports `Project.GetEvaluatedItemIncludeEscaped item` where it reported null. The op's doc says so. The build side already reported `EvaluatedIncludeEscaped`.
- **Wrapper (`tests/all/common/mod.rs`):**
  - `items_meta_design_time` (which dropped the spelling and asserted it null) is gone.
  - `items_meta_spelled` and the new `items_meta_spelled_design_time` share one `items_meta_request(…, design_time)`, which sends `"designTime": <bool>`. The oracle reads only `true` as design-time.
  - `items_meta` is unchanged for its other callers.
- **Test:** `grade` takes `OracleItem`s and, for each row whose `escaped_identity` the probe claims, asserts it equals MSBuild's `escaped`, in both modes. This is as `fsproj_generic_items_generative_diff` does.
- **Showing the `designTime` flag is taken:** new test `the_oracle_takes_the_design_time_flag`. The project has `<Helper Include="a%2Eb" />`, plus `<Helper Include="c" Condition="(" />` under a group gate `'x' == 'y'`. A build gives `[("a.b", "a%2Eb")]`, and a design-time evaluation rejects, because it reads the gated item's illegal condition.

### Mutations (round 2)

| Mutation | Result |
|---|---|
| m1: delete the captured-Include arm of `has_hazard` | **survives** (equivalent on `main`, see above) |
| m1b: `note_identity_outside_package_id_shape` a no-op | survives (the arms of `has_hazard` cover it) |
| m1c: m1b + m1 | **caught** by `a_hazardous_identity_withdraws_the_package_set` only |
| m2: oracle, build mode reports `EvaluatedInclude` as the escaped spelling | caught: `exact_lists_match_msbuild_in_both_evaluations` (`Helper: item "Alpha " is spelt "Alpha%20", by MSBuild "Alpha "`) and `the_oracle_takes_the_design_time_flag` |
| m3: oracle, design-time mode reports `EvaluatedInclude` as the escaped spelling | caught: `exact_lists_match_msbuild_in_both_evaluations`, same message (only the design-time comparison can see it) |
| m4: the probe claims the decoded identity as its escaped spelling | caught: `exact_lists_match_msbuild_in_both_evaluations` (`… is spelt "Alpha ", by MSBuild "Alpha%20"`) |
| m5: oracle ignores `"designTime": true` | caught: `the_oracle_takes_the_design_time_flag` |

Each mutation was applied by a script that restored the file after its run; the tree was clean before the gate.

### Commands (round 2; all under `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo test -p borzoi-msbuild --test all -- fsproj_item_update_generative_diff:: fsproj_generic_items_generative_diff:: computed_metadata_diff:: condition_diff:: fsproj_packageref_generative_diff:: fsproj_project_reference_read_diff:: fsproj_property_table_diff:: path_fixup_expansion_diff:: all_case_groups_are_declared` (the new group, every other group that calls `itemsMeta`, and the declared-groups check) | pass: 81 passed, 8 ignored, 0 failed |
| `cargo test -p borzoi-oracle-harness` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi-oracle-harness` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` | pass |
| `bash tools/ci/corpus-sweeps.sh msbuild` | pass |
| the new group alone, before the mutations | pass (5 tests) |

Not rerun in round 2: the whole `borzoi-msbuild` suite (round 1 ran it). Round 2 changes only the `itemsMeta` op and its wrapper, whose callers are all in the groups above, plus the new test file.

### Commit message

I kept the coordinator's message and replaced its `designTime` paragraph, which no longer held. The new text says the escaped spelling is reported in both evaluations and compared where claimed, and how the flag is shown to be taken. I added a paragraph on the withdrawn corners. The trailer stays as the coordinator wrote it (`Claude Opus 5.6`).

---

# Round 1

- Source commit: `f65782db0` on `origin/claude/night/train-msbuild` (`8ab341a5e` ignored as superseded).
- Ported commit: `bf24a7322345b9dcc2ff3e6820a2e2e6ac266b2f` on `claude/runs-of-updates-graded-1151`, one commit on top of `origin/main` at `4358708`.
- Status: ported. All checks below pass. The pinned manifest moved by 12 lines, every one traced to a `main` change (fe97f7e, #1779). No product fault found.

## Conflicts and how I resolved them

1. **`.gitattributes`**: the overnight side added two `merge=borzoi-manifest` lines, `generic_item_verdicts.txt` (from `7ec3f278b`, #1781, not on `main`) and `item_update_verdicts.txt`. I kept only the `item_update_verdicts.txt` line, because the generic-items manifest is not part of this change.
2. **`crates/msbuild/AGENTS.md`**: `main` had added a `definitions_diff` paragraph at the same spot. I kept both, with the `fsproj_item_update_generative_diff` paragraph after it.
3. **`crates/msbuild/tests/all/common/mod.rs`** (not a textual conflict, a missing dependency): the new test calls `common::list_verdict`, which `7ec3f278b` added. I brought **only that one function** from `7ec3f278b`, inserted after `parse_fsproj_with_imports`. Its text is unchanged. `main`'s `parse_fsproj_with_imports` has since changed shape: it now holds the reused evaluation to the reference. I kept `main`'s version, so the 3-way apply of `7ec3f278b`'s hunk was resolved by hand. The other parts of `7ec3f278b` (the generic-items pin and its manifest) are not brought.
4. **`crates/oracle-harness/src/hostile/coverage.rs`**: the overnight commit lowered `PENDING_BACKLOG` level 2 from 83 to 82. On `main` it was already 82, with 82 pending level-2 rows. Deleting the old harness's `pending 2` row leaves 81, so I set the ceiling to 81. After rebasing onto `4358708` (which lowered level 3 from 235 to 234), it conflicted again; the line is now `[(2, 81), (3, 234)]`, matching the table's counts (81 and 234 pending rows).
5. Applied cleanly: `Program.fs`, `main.rs`, `boundaries.tsv`, the new test file, and the deletion of the old harness.

## Checks that the change's argument still holds on today's `main`

- **The old harness is unchanged on `main`.** `git log <merge-base>..origin/main -- …fsproj_packageref_identity_generative_diff.rs` is empty, and the file's diff between the merge base and `main` is empty. So the deletion removes exactly what the overnight commit reviewed.
- **What the old harness graded that is lost.** It graded `ParsedProject::package_references` and `package_references_uncertain` (the public fields, built by `metadata.with_overrides` in `finalize_package_references`). The new one grades the probe's rows (built by the parallel `row.updated_by`).
  - On today's `main` the public fields still have no non-test reader: `crates/lsp/src/project_deferral.rs` says so explicitly, and grep finds no other reader.
  - The public merge on `Update`s is still graded against MSBuild by `fsproj_packageref_generative_diff` (which generates `PackageUpdate` declarations) and `fsproj_packageref_diff`.
  - The old 13 hand-picked corners are all among the new 34 corners (13 old + 1 stranded batch + 20 repeated-update corners).
  - The old floor, at least half of 200 Update-bearing cases committing (141 observed), is replaced by much smaller floors on the probe: 10 of 200 PackageReference lists exact with an Update's value, plus the corners. The overnight commit message already says this; I did not change it.
- **The domain change on `main` (fe97f7e, #1779: "that MSBuild might reject a project withdraws nothing").**
  - `main`'s `crates/msbuild/AGENTS.md` now puts a project a build rejects out of domain, and says a project only design-time evaluation rejects "has a build's values, and is graded against them".
  - The new test's `check()` still asserts `!read.exact` whenever either evaluation rejects, which asks more than `main`'s contract. The AGENTS.md text allows that ("Some differentials still ask that the walk commit nothing for a project MSBuild rejects … Relax one when a change needs it").
  - It passes today, so I did not relax it. **A reviewer may want this relaxed** to match the contract: grade design-time values only where design-time evaluates, and make no claim where the build rejects. If a later generator change makes it fire, that is the reason, not a product fault.
- **The `designTime` flag on `itemsMeta`**: `main`'s `Program.fs` already has the `Evaluation = Build | DesignTime` type that the change reuses, so it applied as is.
- **The `item_pass.rs` restrictions the generator weights depend on.** The comment on `value()` says a `$(…)` in a package item's metadata or a `%(Identity)` anywhere withdraws every package list today. After fe97f7e that is no longer true for a `%(Identity)` under a false gate (see the manifest section). I left the comment as it is (the brief says not to tidy around the change), but it is now slightly stale; worth a look.

## The manifest (`item_update_verdicts.txt`)

Regenerated against `main` with `BORZOI_UPDATE_MANIFESTS=1`. **12 lines differ from the overnight one**, all `not exact` → `exact`; no `count` line or corner line moved:

```
case 0030 PackageReference        exact, 1 rows: clean
case 0132 PackageVersion          exact, 3 rows: clean | clean | clean
case 0158 GlobalPackageReference  exact, 3 rows: clean | clean | clean
case 0172 PackageVersion          exact, 1 rows: clean
case 0197 PackageVersion          exact, 3 rows: clean | clean | clean
case 0268 GlobalPackageReference  exact, 3 rows: clean | clean | clean
case 0392 PackageVersion          exact, 2 rows: clean | clean
case 0583 GlobalPackageReference  exact, 3 rows: clean | clean | clean
case 0634 Helper                  exact, 1 rows: clean
case 0663 GlobalPackageReference  exact, 1 rows: clean
case 0666 FrameworkReference      exact, 3 rows: clean | clean | clean
case 0829 Helper                  exact, 2 rows: clean | clean
```

**Why:** I dumped the 12 projects. Each has an `Update` with a `%(Identity)` metadatum whose group or element gate is false (`'$(Switch)' == 'false'` with `Switch=true`). Smallest example (case 0583):

```xml
<ItemGroup>
  <GlobalPackageReference Include="Beta.Core;Delta_Pkg;BETA.CORE" Version="2.0" />
</ItemGroup>
<ItemGroup>
  <GlobalPackageReference Update="Delta_Pkg;alpha" IncludeAssets="%(Identity)" Condition="'$(Switch)' == 'false'" />
</ItemGroup>
```

Overnight, the walk judged such deferred elements for a possible rejection (`rejection::judge_deferred`) and withdrew the list. fe97f7e removed that judgement, so the list is now exact. Because the `Update` never runs, no "exact with an update's value" count moves.

**Attribution, checked, not assumed:** in a scratch worktree with the new test and the overnight manifest, the pin test **passes** at fe97f7e's parent (`3ba7aad`). At `fe97f7e` it fails with exactly these 12 lines (diffed, identical).

**Graded, not just pinned:** `exact_lists_match_msbuild_in_both_evaluations` passes on `main`. That test fails on an exact list whose project either evaluation rejects, and compares every other exact list. So all 12 newly exact lists were evaluated by MSBuild both ways and matched it.

There is no Linux-versus-macOS movement that I can see. The test runs the walk with an empty environment and no SDK, and the only moved lines are explained by fe97f7e. I cannot run it on macOS to confirm.

## Commands run (all under `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

| Command | Result |
|---|---|
| `cargo test -p borzoi-msbuild --test all fsproj_item_update_generative_diff::every_verdict_is_pinned` (before regenerating) | **FAILED**: the 12 moved lines above |
| `cargo test -p borzoi-msbuild --test all fsproj_item_update_generative_diff::` (oracle-graded, before regenerating) | 2 pass (`exact_lists_match_msbuild_in_both_evaluations`, `a_stranded_update_is_declined`), pin test failed as above |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test … every_verdict_is_pinned` | pass, manifest rewritten (12 lines) |
| attribution: pin test at `3ba7aad` / at `fe97f7e` (scratch worktree) | pass / fails with the same 12 lines. (First attempts failed to compile because I had not copied `items_meta_design_time` into the worktree; fixed and rerun.) |
| `cargo fmt --check` | pass |
| `cargo test -p borzoi-oracle-harness` | pass (255 unit + others; 0 failed) |
| `cargo test -p borzoi-msbuild` (whole crate) | pass: 1657 unit, 442 integration (45 ignored), 0 failed; 1166 s |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi-oracle-harness` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` | pass |
| `bash tools/ci/corpus-sweeps.sh msbuild` | pass (all steps rc 0) |
| after rebasing onto `4358708`: `cargo fmt --check`, `cargo test -p borzoi-oracle-harness`, the new group plus `all_case_groups_are_declared`, workspace clippy | all pass (the group ran 4 tests: its 3 plus `all_case_groups_are_declared`; a first attempt passed two filters without `--` and cargo refused it, so it was rerun) |

The whole-crate msbuild suite, the msbuild sweeps and the docs ran on the commit before the rebase onto `4358708`. The rebase brought only cst/print/lsp changes and the hostile table, so I reran only the checks those could affect (last row).

## Mutations (the change is tests only, so I mutated the code the tests grade)

| Mutation | Caught by |
|---|---|
| A: `finalize_package_references` matches an `Update` to an `Include` case-sensitively (`include.id == item.id` for `eq_ignore_ascii_case`) | `exact_lists_match_msbuild_in_both_evaluations` (Alpha reads `%(Version)` 1.0.0, MSBuild 2.0.0) and `every_verdict_is_pinned` (`count PackageReference repeated updates` 4 → 3) |
| B: drop `include.row.updated_by(&item.row)` (an Update's value never reaches the probe row) | `exact_lists_match_msbuild_in_both_evaluations` (same mismatch) and `every_verdict_is_pinned` ("only 0 of 200 PackageReference lists are exact with an update's value") |
| C: oracle `itemsMeta` ignores `"designTime": true` (always `Build`) | `exact_lists_match_msbuild_in_both_evaluations`, through the wrapper's assertion "a design-time item reports an escaped spelling" |

All three were reverted, and the tree was clean before the gate ran. For A and B the graded test's first failure came from a corner, since corners run first. **I did not check whether the 1000 generated cases alone catch A or B.**

## Not checked

- macOS: everything ran on Linux.
- The workspace-wide `cargo test`, the other crates' sweeps and `tools/ci/project-corpus-gate.sh`. The change is tests-only under `crates/msbuild/tests`, `crates/oracle-harness`'s table and `tools/msbuild-condition-oracle`, but the oracle is shared with other msbuild differentials, which all passed in the whole-crate run.
- Codex review (left to the coordinator, as the brief says).
- Whether the generated cases alone (without the corners) catch mutations A and B.

## For a reviewer

- The rejection asserts in `check()` are stricter than `main`'s domain since fe97f7e (see above).
- The `value()` doc comment is now partly stale after fe97f7e.
- The commit message is written fresh. **Its trailer reads `Co-Authored-By: Claude Opus 5.5`, not the `Claude Opus 5.6` the brief names.** This session runs on Opus 5.5, and I did not want to misattribute it. Amend if the house rule should win.
- I pushed an earlier version of this branch (a work-in-progress commit) to satisfy a session hook, then force-pushed the final commit over it. The branch holds only the final commit.
