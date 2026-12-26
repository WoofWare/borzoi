# Report: #1189b, two references to one project (as it stands)

- **Commit:** `52b225f` on `claude/shared-project-references-decline-1189b`, one commit on the first half `eb1822d` (`claude/reference-contribution-is-the-builds-1189`), which sits on `origin/main` `3811aca`.
- **State:** pushed as it stands, at your request, while the design review of the first half's point 1 runs. If the review settles on reading restore's own assets file, most of this change would go.
- **Not done on this head:** the full `cargo test -p borzoi` and `-p borzoi-msbuild`, and the sweeps (see "Commands run").

## What it does

The round-2 rule for shared projects, rebuilt on the first half with the four fixes you asked for. Neither NuGet's merge nor which reference the common targets count is modelled.

- **Plain** (`is_plain_reference`) means none of `ReferenceOutputAssembly`, `IncludeAssets`, `ExcludeAssets`, `PrivateAssets`, `OutputItemType`, or the unmodelled P2P metadata.
- **Within one project** (`contested_duplicates`, used by `edges_of` and by `ProjectEvaluation::inexact_references`): references to one project, not all plain, become one edge where the first stands. That edge follows the meet of what each allows alone and is inexact. The explainer names it.
- **Across the graph** (`contested_targets`): a project that more than one reference reaching the entry references, not all plain, is cut to the meet of what they allow. The references counted are the entry's, and those of non-entry F# nodes reached over `Full` edges. The walk then runs again over the same node answers, with nothing re-evaluated (`cut_edges`):
  - the entry's edge to the project is met with the cut;
  - another node's edge to it is kept only if the cut allows the whole subtree;
  - the entry is marked incomplete.

## The four fixes

1. **P1, path identity.** Grouping and cuts key targets by `paths::path_dedup_key` (ASCII case folded on macOS and Windows, components folded elsewhere). Edges keep the spelling they are read by. Pinned by `contested_duplicates_are_shared_targets_with_a_flagged_reference`:
   - a recased spelling is one project exactly where `paths_equal` says so (so on Linux, two);
   - a spelling with `/./` and `//` is one project.

   The mutation keying duplicates by spelling fails it.
2. **P2, facts of the served build only.** A node reports reference facts only for the evaluation whose edges it serves:
   - the outer one, at each of its six returns;
   - the seeded inner build, when that is served;
   - every evaluation, only for the multi-framework intersection, the one case where the served edges are several evaluations'.

   Facts are kept per evaluation, so one reference read under two frameworks counts once: a node holds as many references to a target as its most in any one framework. The new `a_reference_of_a_framework_not_served_contests_nothing` covers this. In it, X is seeded to `net8.0` and references C with no assets only under `net10.0`, beside the entry's plain reference to C; C keeps its subtree, exactly. The mutation that publishes the outer facts for a seeded node fails it, and summing the counts over frameworks fails `contested_targets_are_shared_with_a_followed_project`.
3. **P2, quadratic.** `contested_duplicates`, the duplicate merge in `edges_of` and `contested_targets` are each one hash pass. The explainer computes the duplicates once per project, not once per reference. A test-only work counter (`workspace::work`) holds them linear:
   - `shared_project_rules_are_linear_in_references`: a graph where the entry and Mid each reference *n* projects, and a list of *n* references to *n*/2 projects, for *n* = 200 and 2000. Each count is bounded by a constant times *n*.
   - `reporting_duplicates_is_linear_in_the_references`: the same for the whole explainer.
4. **Two projects other than the entry.** The rule counts references from any reached node, so Mid → P and Side → P with different metadata is cut too. The pair grid has this as a fourth family, `TwoTransitive`. The hand-built case is in `contested_targets_are_shared_with_a_followed_project`, and the mutation restricting the rule to projects the entry references fails it.

The second walk's removal of other nodes' edges is pinned by `compile_closure_excluded_target_reachable_transparently_is_cut_to_its_output`; the mutation keeping those edges fails it.

## The pair grid

`edge_pair_grid_matches_msbuild` (`#[ignore]`d, about 9 minutes) takes every ordered pair of 12 shapes on two references reaching one F# or C# project, in four families of one real build each: a direct and a transitive reference, two direct ones, two one step in, two from different projects. That is **1152 cells. None is wrong, and 8 are exact**: the plain pair of each family, for F# and for C#. 377 of the 1144 declines followed what the build has anyway.

On the three round-2 families, `main` gets 317 of 864 cells wrong, and the first half alone 60 (all cells `main` also gets wrong); see `claude/cloud-report/1189`.

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. Written in a worktree on the round-3 first half (`3535428`) while its gate ran, then moved onto `8837cc3` and built in the main checkout, not in a worktree sharing the target directory (that had spoiled a gate run, see `1189`'s report).
2. `cargo clippy -p borzoi --all-targets --all-features -- -D warnings`: clean on the first try. `cargo test -p borzoi --lib -- workspace::tests project_deferral project_graph`: 235 passed.
3. `cargo test -p borzoi --test all reference_set_msbuild_diff:: -- --include-ignored --nocapture`: 26 passed, among them both grids (single 1920 cells, 896 exact; pairs 1152 cells, 8 exact), in 525 s.
4. Five mutations, each failing a unit test (above).
5. Moved onto the round-3b first half `eb1822d`, to carry points 2 and 3. The conflict was in `project_deferral/tests.rs`, where both sides appended tests: I kept both. Then `cargo fmt`, workspace clippy (clean) and the unit tests (237 passed).
6. **Not run on `52b225f`:** the full `cargo test -p borzoi` and `-p borzoi-msbuild`, the sweeps, and the grids after the move. The grids ran on the head before the move, which differs only by the first half's points 2 and 3.

## Not checked

- macOS's case folding is pinned only by its agreement with `paths_equal`. On Linux the recased spelling is two projects, so the macOS answer is not exercised here.
- A shared project whose transitive path runs through a C# project, which the walk cannot see inside.
- The whole-project gate.
