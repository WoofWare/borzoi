# Report: #1189d, round 2 (first review's two points)

- **Commit:** `1e4a030` on `claude/disable-transitive-references-1189d`, one commit on `ffdd24c`. It started from your `ef2e988` (the same tree as my `f58d900`) and keeps its two credit lines.
- **Both points are done.** Point 2 makes the covering set take about 100 s here, not near a minute; see below.

## Point 1: the policy is read once per evaluation

`ProjectEvaluation::inexact_references` and the explainer in `deferrals` each read `edge_owner` once and pass it to every reference. Before, each reference read it again, and each read scans the tables of properties that targets write. `edges_of` already read it once.

A test-only counter (`EDGE_OWNER_READS`) holds this. `the_transitive_policy_is_read_once_per_project` reports one reference and then 500, and the policy is read equally often (5 times) for both. With the per-reference reading put back, the 500 cost 1003 reads, and the test fails.

## Point 2: a pair counts only where it can be seen

`row_shows(row, i, j)`: a row whose edge the walk reaches shows every pair. A row one step in, under a `DisableTransitiveProjectReferences` that compares `true` (`true`, `on`), is one the walk stops at `Mid` for. It shows only the pair of its position and that policy, since the reference's own settings are never read.

- `pairwise_cover(sizes, shows)` chooses rows greedily by that rule.
- `covers_every_pair(sizes, rows, shows)` checks exactly that: every pair is in some row that shows it.
- `a_cover_blind_to_reach_misses_a_pair_it_could_show` checks the rule bites: the cover chosen as though every row showed everything passes the blind check and fails `row_shows`. That is the `IncludeAssets=";"` case you found, among others.

**The new cover:** **62 rows** (60 before), plus the restore-only cells, **70 cells: 34 exact, none wrong**.

**The time: 102 s here** (the cover was already near that size before this point). Most of it is the eight entry builds: one for each placement (edge position × the four policy values), each with its own restore, evaluation and compile, after the 30-odd F# projects the cells name.
- **Keeping 1189c's 60-row set and adding a small second one** for the policy against each other setting would not cut the builds: every policy value still needs its own entry for each position.
- **Building the entries in parallel would**, but they share the referenced projects' outputs. I would not risk a flaky test for it without your word.
- **Fewer policy values would also cut it**, but you asked for all four.

## Commands run (round 2)

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git fetch origin refs/reviews/claude/disable-transitive-references-1189d/1`; `ef2e988`'s tree equals `f58d900`'s; `git checkout -B … ef2e988`.
2. Point 1: `cargo test -p borzoi --lib -- project_deferral`: 48 passed. Mutation (per-reference reading): the new test fails with 1003 reads against 5.
3. Point 2: `edge_grid_pairs_match_msbuild` and the reach check passed. The covering set gave 62 rows, 70 cells, 34 exact, 102 s.
4. The gate on the final commit:
   - `cargo fmt --check`, workspace clippy and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: clean.
   - `cargo test -p borzoi`: 1193 unit (2 ignored), 776 integration (29 ignored), all passed, the covering set and the reach check among them.
   - `bash tools/ci/corpus-sweeps.sh lsp`: every step passed.
   - The full grid was not rerun: its runner is unchanged in this round.

---

# Round 1: the entry's `DisableTransitiveProjectReferences` bounds what its references contribute

- **Commit:** `f58d900` on `claude/disable-transitive-references-1189d`, one commit on 1189c's PR head `ffdd24c` (WoofWare/borzoi#2159).
- **What it is:** the policy axis taken out of 1189c, back on top of it with the target-write fix. Its answers may differ from `main`'s, since only the build reads the property. The three things you asked to keep are below.

## The change

- The entry's edges carry its policy (`EdgeOwner`, `TransitiveReferences`), read from its own `DisableTransitiveProjectReferences` through `ParsedProject::property`, as `eb1822d` read it:
  - unset, empty or MSBuild-false includes the transitive projects;
  - MSBuild-true excludes them;
  - anything else, an untrusted read, or a target outside the SDK that may write the property ranges over both.
- With the policy included, every answer is 1189c's.
- With transitive references disabled:
  - an F# entry edge is exactly the target's output where the common targets keep it and its `OutputItemType` is inert;
  - a C# entry edge has no edge and is inexact.
- The explainer names a `DisableTransitiveProjectReferences` borzoi cannot read as the build does. The in-doubt test it names settings by (1189c, round 2) uses an included policy, so a setting's own doubt doesn't depend on the entry's.

## The three things kept

1. **The fix for targets that write it.** `ForeignDefinitions::writes_property_at_build_time` on `foreign_definitions` and `workload_definitions`, computed and escaped names included. A project with such a target reads the policy as unknown. `a_target_that_may_write_the_transitive_policy_leaves_it_unknown` covers four spellings; the mutation removing the check fails it.
2. **A covering set in the ordinary suite.** `edge_grid_pairs_match_msbuild` crosses the property's four values (absent, `true`, `false`, `on`) as a sixth setting. `pairwise_cover` still needs 60 rows, `covers_every_pair` holds them to every pair, and the run gives 68 cells, 32 exact, none wrong. Each placement (edge position, policy value) is its own entry with its own `Mid`.
3. **Nothing followed that 1189c doesn't follow.** `the_transitive_policy_narrows_and_is_exact_only_where_the_output_is_known` holds, over 24,192 shapes under each of the three policies:
   - no edge under a disabled or unknown policy exceeds the included policy's, which is 1189c's;
   - under a disabled policy, an answer is exact exactly where the direct output is known: the output alone on F#, nothing where the common targets refuse it;
   - under an unknown policy, an answer is exact only where both policies give the same exact answer.

## The grid

The full grid, `edge_grid_matches_msbuild` (ignored), runs every cell under all eight placements: **4832 cells, 2948 exact, none wrong** (787 s with the rest of the group). The covering set is as above.

## Mutations

| Mutation | Caught by |
|---|---|
| No target-write check | `a_target_that_may_write_the_transitive_policy_leaves_it_unknown` |
| A disabled policy read as included | `the_entrys_transitive_policy_bounds_its_edges`, the narrowing property, `the_entrys_transitive_policy_and_escaped_asset_lists_are_reported` |
| An unknown policy read as disabled | the same three, and the target-write test |

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/disable-transitive-references-1189d 509a109` (1189c's tree). The policy came back from `eb1822d`, adapted to 1189c's classifier and tests (`owner_of(is_entry)` in the tests).
2. `cargo test -p borzoi --lib -- workspace::tests project_deferral`: 218 passed, with the new property and the explainer property extended over all three policies.
3. `cargo test -p borzoi --test all reference_set_msbuild_diff:: -- --include-ignored`: 27 passed (785 s). That covers the covering set (68 cells, 32 exact) and the full grid (4832 cells, 2948 exact), none wrong.
4. The three mutations above.
5. Rebased onto `ffdd24c` (the same tree as `509a109`).
6. The gate on `f58d900`:
   - `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: clean.
   - `cargo test -p borzoi`: 1192 unit (2 ignored), 775 integration (29 ignored), all passed, the covering set among them.
   - `bash tools/ci/corpus-sweeps.sh lsp`: every step passed.

## Not checked

- The `msbuild` suites and sweeps: this change touches only `crates/lsp`.
- The whole-project gate.
