# Report: #1189d, narrowed (for round 4)

- **Commit:** `7ba2e20` on `claude/disable-transitive-references-1189d`, one commit on `origin/main` `8b90ee6`, with both credit lines. It was rebuilt from `main`, not cut down from `143127a`: `compile_edge_kind` is `main`'s, byte for byte.
- **The claim:** when the entry's `DisableTransitiveProjectReferences` is literally `true`, a plain F# reference that `main` follows exactly and in full contributes exactly its own output. Any other reference `main` follows in full, with the setting on or not known to be off, is declined. Known off is unset, empty or a literal `false`.
- **`main` keeps a Nerdbank-shaped project complete.** I checked this first, as you asked. On `main`, nothing in `crates/lsp`'s reference path reads `writes_property_at_build_time`; only `sdk_language.rs` does, for `LangVersion`. Test 3 below passes with the policy forced off, which is `main`'s behaviour.

## The design review's fault, shown

With `names_property_at_build_time` swapped back to `writes_property_at_build_time` (round 3's choice), test 3 fails. The setting is absent, and the App only has a target writing `PropertyName="%(X.Identity)"`, as Nerdbank.GitVersioning's do. We lose `Deep`: "msbuild-only (we under-resolve): Deep …", ours 169 references against MSBuild's 170. The entry is marked incomplete.

## The shape

- `workspace::under_transitive_policy(main, policy, fsharp)`, applied after `compile_edge_kind` to an entry edge:
  - `main`'s edge isn't `Full`, or the setting is known off: unchanged;
  - `Full`, on, F#: `OutputOnly`, with `main`'s exactness;
  - `Full`, on, C#: no edge, inexact;
  - `Full`, unknown: as for on, but inexact.
- `ProjectEvaluation::transitive_policy` reads the setting:
  - `Unset`, `""` or `"false"`: off;
  - `"true"`: on;
  - any other value, an untrusted read, or a target outside the SDK that *names* the property (`names_property_at_build_time`, on `foreign_definitions` and `workload_definitions`): unknown.
  - Its documentation says a computed name that happens to produce it stays wrong, as on `main`, and points to the `sdk_language` note.
- `ProjectEvaluation::contributions(is_entry)` gives each kept reference with its final contribution, reading the policy once. `edges_of` (compile closure) and `inexact_references` both read it, so they can't disagree.
- **The report.** A reference in doubt by its own metadata still gets `main`'s line from `render_inexact_reference`, which is unchanged. A reference in doubt only through the policy is told in one line for the project: "the project's DisableTransitiveProjectReferences: borzoi cannot say what the build references through its references under it".

**Deleted, compared with `143127a`:**
- `EdgeOwner` and its policy worlds, and `contribution_under`;
- every change to `render_inexact_reference`;
- the read counter and its test;
- the 24,192-shape policy property;
- every change to the grid (the policy dimension, `row_shows`, the design-time placements and pins). #2170 has the design-time gap.

## Size

| | Files | Lines added | Lines removed |
|---|---|---|---|
| `143127a` (round 3) | 4 | 901 | 102 |
| `7ba2e20` (now) | 3 | 319 | 16 |

About a third. Of the 319, about 160 are the four real-build tests and their helper, and 40 the table.

## What a project loses compared with round 3

1. **Any spelling of `true` but `true`.** Round 3 read the setting as MSBuild does: `True`, `TRUE`, `on` and `yes` were disabled, exactly. Now they are unknown. An F# reference keeps only its output, but inexactly, so the env is marked incomplete and the project loses its assembly answers. Likewise `False`, `off` and `no`: round 3 read them as off, exactly; now they are unknown too, so even a project that turns the flow on by one of those spellings is incomplete.
2. **A target writing the property under a computed name** isn't seen any more. Round 3 took that as unknown (the fault above, the other way). Such a project's answer is now wrong where the write produces the name and runs, as it is on `main`.
3. **The per-reference wording.** Round 3 named the policy beside each reference's own settings; now it is one line for the project.

What it gets back: a project with a package whose targets write computed names (59 of the user's project files with Nerdbank.GitVersioning) keeps its reference set complete. And no answer is exact under the policy that isn't exact without it, by construction rather than by a guard.

## Tests

- Real builds (`reference_set_msbuild_diff.rs`, helper `transitive_policy_case`):
  1. `a_disabled_transitive_policy_keeps_an_fsharp_references_output_alone`: the setting `true`, F# Lib. The sets match, `Lib` is in and `Deep` isn't, and `references_incomplete` is false.
  2. `a_disabled_transitive_policy_follows_no_csharp_reference`: C# Lib. MSBuild has `Lib` and not `Deep`; we have neither and fabricate nothing; the entry is incomplete.
  3. `a_computed_target_write_leaves_the_transitive_policy_off`: the setting absent, and a target writing `PropertyName="%(X.Identity)"` (never run). The sets match, `Deep` is in, and the entry is complete.
  4. `a_target_naming_the_transitive_policy_leaves_it_unknown`: a target that names the property (never run, so MSBuild has `Deep`). We follow `Lib` only, fabricate nothing, and the entry is incomplete.
- The table: `the_transitive_policy_takes_only_what_flows`, 36 rows: edge (none, `OutputOnly`, `Full`) × exact × setting (off, on, unknown) × language. The expected values are written out in the test, not derived from the function.

## Mutations

| Mutation | Caught by |
|---|---|
| `writes_property_at_build_time` for `names_…` | test 3 (`Deep` lost) |
| The policy always off (`main`'s behaviour) | tests 1, 2 and 4; test 3 passes, which is the check that `main` keeps that project complete |
| No `edge != Full` guard | the table |
| No known-off guard | the table |
| F# on gives `Full` | the table |
| F# on is always exact | the table |
| C# on gives `OutputOnly` | the table |
| Unknown keeps the exactness | the table |

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. Wrote the change in a worktree from `origin/main` while 1049's gate ran, then `git reset --hard origin/main` (`d9c46e2`) on the branch and applied it: clean.
2. `cargo test -p borzoi --lib -- the_transitive_policy_takes_only_what_flows project_deferral`: 46 passed.
3. `cargo test -p borzoi --test all -- reference_set_msbuild_diff::a_disabled_transitive reference_set_msbuild_diff::a_computed_target reference_set_msbuild_diff::a_target_naming`: 4 passed (14 s).
4. The mutations above, each reverted.
5. The gate on `c2b0278` (on `d9c46e2`):
   - `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: clean.
   - `cargo test -p borzoi`: 1188 unit (2 ignored) and 779 integration (29 ignored) tests passed.
   - `bash tools/ci/corpus-sweeps.sh lsp`: every step passed.
6. Rebased onto `8b90ee6`, which changes only `crates/corpus-diff` (which depends on the lsp, not the other way). Workspace clippy on `7ba2e20`: clean. The tests were not rerun.

## Not checked

- The full edge grid (ignored): it is `main`'s again, and the policy no longer touches it.
- The `msbuild` suites: this change touches only `crates/lsp`.
- The whole-project gate.

## For the reviewer

- Loss 1 is the biggest. A case-insensitive `true`/`false` would get most of it back without opening the computed-name hole. I kept "literally", as you specified.

---

# Report: #1189d, round 3 (second review's two points)

- **Commit:** `143127a` on `claude/disable-transitive-references-1189d`, one commit on `origin/main` `55629dd`. It started from your `1b377cf2f` (the round-2 review's head) and keeps its two credit lines. Rebased with `git rebase --onto origin/main ffdd24c01` (1189c merged as `82c260c`), then onto `55629dd`. Both rebases were clean.
- **Both points are done.** The design-time placement is in the full grid. It shows that plain `ReferenceOutputAssembly="false"` is wrong there on `main` too, so I pinned it, as you asked.

## Point 1 (P2): the policy only takes away what flows

**The rule.** `compile_edge_kind` is now `contribution_under` (the old body), plus a guard. On an entry edge under a policy other than `Included`, an exact answer stays exact only where the same reference's answer under `Included` is exact too. Otherwise the edge stays as it was, and the answer becomes inexact. So `" true "` with the policy disabled keeps its edge (none, for that value) and is in doubt, as it is without the policy.

**The property.** `the_transitive_policy_narrows_and_is_exact_only_where_the_output_is_known` now also checks, over its 24,192 shapes under each policy:
- exact under disabled or unknown ⇒ exact under included;
- where the disabled policy's known answer is in doubt under included, the disabled answer keeps that edge and is inexact.

**What it costs.** Without the guard, the property fails on **3912 of 24,192** shapes: those are the answers the guard withdraws. Most are doubts about the flow alone, which a disabled policy really does settle, e.g. `ExcludeAssets="co%6dpile"` (F#, OutputOnly, exact under disabled). They now decline. This is the narrow claim you asked for: an answer is exact only where every setting is one 1189c is sure of. The explainer names those references by their doubtful settings, as with the policy off. `an_inexact_reference_of_known_metadata_names_its_settings` still passes over all three policies.

**The design-time placement** (full grid, ignored). `every_placement_and_design_time` adds the entry's own edge of a design-time build under each of the four policy values, entries `DesignTime0..3`, each with `DesignTimeBuild=true` and `BuildProjectReferences=true`. That is four more entries; the full grid is now 7248 cells.

**What it found.** 160 cells are wrong under **every** policy value alike, absent included, so this is `main`'s gap and not the policy's:
- the exact answer is "nothing", and the design-time build references the target's output, and nothing more;
- the cells are exactly those whose `ReferenceOutputAssembly` the common targets refuse (`false` and `%2574rue`, 72 each; `" true "` only where compile is also blocked, 16, the others being inexact), and whose `BuildReference` is not `false`.

`BuildReference="false"` cells are right: the targets skip those references in a design-time build too. My first pin missed that, and the grid caught it.

**How it is pinned.** By rule, both ways, policy by policy: `design_time_keeps_a_refused_output`, plus `DESIGN_TIME_WRONG_PER_POLICY = 160`. Every other failure in a design-time placement, and every failure outside one, still fails the grid. **For you to file:** with `DesignTimeBuild=true` (and `BuildProjectReferences=true`), `ResolveProjectReferences` keeps a reference's output whatever `ReferenceOutputAssembly` says. The classifier commits "nothing" for a refused output. A project that sets `DesignTimeBuild` itself is the route.

**The P2 example itself** (disabled, design-time, `" true "`, no other metadata) is now inexact, so it is not in the pinned set. The build references `Lib.dll` there and our edge is none, which is allowed now that the cell declines.

## Point 2 (P3): one read, and the test says one

`deferrals` reads `edge_owner(true)` once. It reuses that read for the list of inexact references (`inexact_references_of(owner)`, a new private helper that `inexact_references` also calls) and for rendering. Before, it read the policy three times: through `may_lack_reference_edges`, through `inexact_references`, and for rendering. `the_transitive_policy_is_read_once_per_project` now asserts **exactly one read** for one reference and for 500. With `may_lack_reference_edges(true)` put back as the gate, it fails with 2 against 1.

## Grid counts

| Grid | Cells | Exact | Wrong |
|---|---|---|---|
| Full (ignored), round 2 | 4832 | 2948 | 0 |
| Full (ignored), now | 7248 (4832 plus 2416 design-time) | 3640 | 0 outside design time; 160 per policy pinned in it |
| Covering set, round 2 | 70 | 34 | 0 |
| Covering set, now | 70 | 29 | 0 |

The covering set's 5 fewer exact cells are the guard's withdrawals. Its time is unchanged (about 100 s).

## Mutations

| Mutation | Caught by |
|---|---|
| No guard (the policy's own exactness) | `the_transitive_policy_narrows_…`: 3912 of 24,192 |
| `deferrals` gating on `may_lack_reference_edges(true)` again | `the_transitive_policy_is_read_once_per_project`: 2 reads against 1 |
| A pin of every refused output, `BuildReference="false"` included | the full grid: 16 pinned cells under each policy are right |

## Commands run (round 3)

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git fetch origin refs/reviews/claude/disable-transitive-references-1189d/2` (its parent `1b377cf2f`), then `git rebase --onto origin/main ffdd24c01`: clean.
2. `cargo test -p borzoi --lib -- transitive_policy exact_answers_are_the_literal project_deferral`: 52 passed. The two mutations above failed as described.
3. `cargo test -p borzoi --test all reference_set_msbuild_diff:: -- --include-ignored`, three runs:
   - 1st: 27 passed, and the full grid failed on the empty design-time pin (640 cells, the same 160 under each policy), which is how I found them;
   - 2nd: the pin was too broad (16 `BuildReference="false"` cells right);
   - 3rd (the grid alone): passed, 7248 cells, 3640 exact.
   The covering set gave 70 cells and 29 exact in the first run.
4. The gate, on `143127a` (rebased onto `55629dd`):
   - `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: clean.
   - `cargo test -p borzoi`: 1193 unit (2 ignored), 776 integration (29 ignored), all passed, the covering set among them.
   - `bash tools/ci/corpus-sweeps.sh lsp`: 11 passed.
   - The full grid's last run was on the same tree before the rebase onto `55629dd`, which touched no file of this change.

## Not checked

- The `msbuild` suites: this change touches only `crates/lsp`.
- The whole-project gate.
- A design-time build through any route other than the project setting `DesignTimeBuild` itself, e.g. an IDE's global property. The pin covers what the grid builds.

---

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

