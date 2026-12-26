# Report: #1189d, the entry's `DisableTransitiveProjectReferences` bounds what its references contribute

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
