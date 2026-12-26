# Report: #1189, round 3b, first half (third review)

- **Commit:** `eb1822d` on `claude/reference-contribution-is-the-builds-1189`, one commit on `origin/main` `3811aca`. It started from your `57fa082` (the same tree as my `8837cc3`) and keeps its two credit lines.
- **Points 2 and 3 are fixed.** **Point 1 is large: I have not changed code for it, and I ask for the independent design review you offered.** The evidence and the options are below.
- **1189b:** points 2 and 3 are carried into it. Its state is in `claude/cloud-report/1189b`.

## Point 1: restore and the build evaluate different metadata

### Shown real (SDK 10.0.401)

Each probe is App → Lib → Deep, all F#, built with `dotnet msbuild -restore -t:Build -getItem:ReferencePath`. The column on the right is what the first half answers.

| Probe | Setting on App's reference to Lib (or App's property) | `ReferencePath` | first half |
|---|---|---|---|
| P | nothing | Lib, Deep | `Full`, exact: right |
| A | `<ReferenceOutputAssembly Condition="'$(ExcludeRestorePackageImports)' != 'true'">on</…>` | Lib, Deep | `OutputOnly`, exact: **wrong, a regression** (`main` is right) |
| A2 | the same under `'$(MSBuildIsRestoring)' != 'true'` | Lib, Deep | **wrong, a regression** |
| B | `ReferenceOutputAssembly="$(Roa)"`, with `Roa=on` set under A's condition | Lib, Deep | **wrong, a regression** |
| C | `DisableTransitiveProjectReferences=true` under A's condition | Lib | `OutputOnly`, exact: right (the build reads it, not restore) |
| E | a target before `ResolveProjectReferences` sets `ReferenceOutputAssembly=on` | Lib, Deep | `Full`, exact: right by luck |
| F | a target before `ResolvePackageAssets` sets `DisableTransitiveProjectReferences=true` | Lib | was `Full`, exact, wrong (`main` too); **fixed by point 2** |
| G | a target before `_GenerateProjectRestoreGraphPerFramework` sets `ReferenceOutputAssembly=false` | Lib | `Full`, exact: wrong, as on `main` |
| T | `<IncludeAssets Condition="'$(TargetFramework)' == ''">none</…>` | Lib, Deep | right: restore's per-framework evaluation sets the framework too |

### Every way the two evaluations differ

I read `NuGet.targets`, the SDK's targets and the probes:

1. **Restore's global properties:** `ExcludeRestorePackageImports=true`, `MSBuildIsRestoring=true`, `MSBuildRestoreSessionId` (a fresh GUID), and those of `restore.rs`'s own command line when the LSP restores. Any condition or value that reads one evaluates differently (A, A2, B).
2. **Package `build/` imports.** `obj/*.nuget.g.props` and `.targets` import packages' `build/*.props` and `*.targets` only under `'$(ExcludeRestorePackageImports)' != 'true'`, so restore never sees what they add: an `ItemDefinitionGroup` default, an `Update`, a property a reference's metadata reads. This is item 1's mechanism (not probed with a real package here).
3. **Target-time writes.** The build runs targets before `ResolveProjectReferences` and `ResolvePackageAssets` (E, F). Restore runs targets before its graph targets (G). Neither is in any evaluation. This is also true on `main`.
4. **`TargetFramework`.** Restore evaluates each framework with the framework as a global property, as the LSP's served inner build does. They part only where a project body writes `TargetFramework` itself and a global outranks it. Not seen in the probes.
5. **The referenced projects.** Restore evaluates every project of the graph under the same globals, so items 1 to 4 apply to a non-entry project's references too.

### What the evaluator already records, and why it doesn't suffice

- A metadatum is `Unknown` when its value or gate reads a name the walk doesn't trust (`condition_reads_untrusted_value`, `unpinned_root`, `raw_uses_sdk_package_taint`). But restore's globals are names the build leaves *undefined*, which the environment model reads exactly. So probe A's metadatum is `Known("on")`, correctly for the build.
- `ForeignDefinitions` records which documents hold conditions and expansions and which metadata names they define, but not *which names* a given reference's metadata read. `unlike_nuget` is about the shape of `nuget.g.props`, not about restore's view.
- `ForeignDefinitions` records target-time writes of properties (`build_time_properties`; point 2 uses it), not of items, so E and G have no record.

So a sound rule needs one of three new things:

1. **A second evaluation of each walked project under restore's globals,** comparing each reference's presence and its four NuGet-read metadata (`ReferenceOutputAssembly`, `IncludeAssets`, `ExcludeAssets`, `PrivateAssets`), and declining NuGet's reading where they differ. This covers items 1, 2, 4 and 5 with the existing evaluator and no new tracker. It costs one more evaluation per F# node of the compile walk. Item 3 also needs a new `ForeignDefinitions` record of `ProjectReference` writes inside targets, graded by `definitions_diff`. `MSBuildRestoreSessionId` has no value to evaluate with, so a read of it must count as untrusted.
2. **A record, per reference, of the names its metadata and gates read,** declining where any is a restore global or came from a package import. This is a second provenance tracker, which you asked me not to add.
3. **Reading restore's own answer: the entry's `obj/project.assets.json`.** The SDK takes `_TransitiveProjectReferences` from it, and the LSP already reads that file for packages (assuming it is fresh, #1044). Its `targets` section lists, per framework, the project libraries that flow and their compile assets. In the probes it is right where we were wrong: in A it lists Lib and Deep, as restore saw the default; in G it lists neither project, as the target removed the reference from restore's graph. With it, the transitive half of `ReferencePath` is restore's own record instead of a model of NuGet. That would drop NuGet's `ReferenceOutputAssembly` reading, the escapes, the empty-list rule, and most of 1189b (the first-of-duplicates and direct-over-transitive rules are NuGet's, already applied in the file). The direct half would stay with the common targets' reading of the build's evaluation, plus `DisableTransitiveProjectReferences` and `OutputItemType`. **This is a structural redesign,** which `CLAUDE.md` sends to an independent review before any code.

Options 1 and 2 grow the model; option 3 replaces most of it with an artefact restore already wrote. My guess is that option 3 is the right one. But it changes the claim's foundation (freshness of the assets file, multi-framework entries, entries the LSP restores itself), so I am stopping here, as you asked, rather than growing the code.

**What a decline would cost ordinary projects:** not measured, because no rule is implemented. By construction, options 1 and 3 decline nothing on a project whose references read no restore global, no package import and no target, which is what plain projects have. Option 2 depends on how precisely names are recorded.

### The grid dimension you asked for

I haven't added it. Every setting written plainly, under a restore-only condition, by a package's props and rewritten by a target is the right dimension for whichever option the review picks; the probes above are its first nine cells. A package's props needs a local package feed in the fixture, which I have not built.

## Measurement: project references in the real corpora available here

Asked for: how many project references carry metadata NuGet reads (`ReferenceOutputAssembly`, `IncludeAssets`, `ExcludeAssets`, `PrivateAssets`), or a condition on them or on their metadata. These are numbers only; no code was kept.

**Corpora.** The project-gate corpus (`nix/project-corpus.json`) is cloned from other repositories, outside this session's scope. The two real corpora the devshell pins were counted instead: the F# compiler's source (`BORZOI_CORPUS`, which the `msbuild-corpus` sweep evaluates) and Myriad (`BORZOI_MYRIAD_CORPUS`). The count is a static XML scan of every `*proj`, `.props` and `.targets` file, all of which parsed.

| | F# compiler (232 files) | Myriad (7 files) |
|---|---|---|
| `<ProjectReference>` items (Include) | 187 | 6 |
| with NuGet-read metadata | 23 | 1 |
| under a condition (on the item or an enclosing group, `Choose` or `When`) | 29 | 0 |
| with a conditioned metadatum | 1 | 0 |
| **with either** | **49 (26 %)** | **1** |
| `Update`/`Remove` items | 1 (conditioned, with a conditioned metadatum) | 0 |
| in an `ItemDefinitionGroup`, or inside a target | 0 | 0 |

- **The metadata:**
  - `ReferenceOutputAssembly`: 21 (all `false` or `False`);
  - `ExcludeAssets="compile"`: 3;
  - `PrivateAssets="all"`: 2 in the F# compiler and 1 in Myriad.
- **No escapes, no padded spellings, no `on`.**
- **What the conditions read:** `FSHARPCORE_USE_PACKAGE` 16, `BUILDING_USING_DOTNET` 4, `TargetFramework` 4, `Configuration` 3, `TargetFrameworkIdentifier` 2, `FSharpNetCoreProductTargetFramework` 1, `FcsReferenceType` 1.
- **None reads a restore global** (`ExcludeRestorePackageImports`, `MSBuildIsRestoring`, `MSBuildRestoreSessionId`). The `TargetFramework` conditions are the kind restore's per-framework evaluation decides as the build does (probe T).

## Point 2: a target may write `DisableTransitiveProjectReferences` (done)

`ProjectEvaluation::edge_owner` reads the policy as `Unknown` wherever `foreign_definitions` or `workload_definitions` says a target may write the property. That matches computed and escaped names, as `sdk_language.rs` does for compiler switches. The explainer says so: "… which borzoi cannot read as the build does (a value it does not trust or that is no MSBuild boolean, or a target that may write it before the build reads it)". Probe F is the real-build evidence.

The test `a_target_that_may_write_the_transitive_policy_leaves_it_unknown` covers four spellings: plain, lower-case, escaped through a task's `Output PropertyName`, and computed (`$(N)`). A target writing another property leaves the policy as evaluated. With the check removed, the test fails.

## Point 3: `IncludeAssets=";"` named (done)

`IncludeAssets=";"` (any list naming no asset kind) now reads "IncludeAssets=";", which names no asset kind: NuGet's restore reads it as its default, every asset, so what flows through the reference may be more than borzoi follows". Pinned by `an_include_assets_naming_nothing_is_reported_as_itself`.

## Commands run (round 3b)

1. `git fetch origin refs/reviews/claude/reference-contribution-is-the-builds-1189/3`; `57fa082` has the same tree as `8837cc3`. `git checkout -B … 57fa082`.
2. Nine probe builds by hand (table above), and their assets files read.
3. Points 2 and 3:
   - `cargo test -p borzoi --lib -- project_deferral workspace::tests` **failed** first: XML refuses `%` in an element name, so I moved the escaped and computed cases to a task's `Output PropertyName`. A type error followed, which I fixed. Then 214 passed.
   - The mutation removing the build-time check fails the new test.
4. Gate on the amended commit (base `5041286`):
   - passed: `cargo fmt --check`; `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`; `cargo test -p borzoi` (1170 unit, 2 ignored; 772 integration, 29 ignored); `edge_grid_matches_msbuild` (1920 cells, 896 exact, unchanged); `bash tools/ci/corpus-sweeps.sh lsp` (all steps).
   - **Workspace clippy failed** on a needless borrow in the new test. I fixed it and reran clippy clean. The change is test-only and moves no behaviour, so I didn't rerun the suite for it.
   - Only `crates/lsp` changed since round 3's full run, so `cargo test -p borzoi-msbuild` and the `msbuild` sweeps were not rerun; they last passed on `5041286`.
5. `origin/main` moved one commit (`3811aca`, one `borzoi` test file), and the rebase was clean. On `eb1822d` these passed: workspace clippy, `cargo test -p borzoi --lib` (1170), and `reference_set_msbuild_diff::` together with the changed `fcs_bridge::` (27 passed).

---

# Round 3, first half (one reference at a time, nothing new followed)

- **Commit:** `8837cc3` on `claude/reference-contribution-is-the-builds-1189`, one commit on `origin/main` `5041286`. It replaces `5f8388a` there (pushed with a lease pinned to it).
- **The second half** (two references to one project, with the pair grid) is a separate change on `claude/shared-project-references-decline-1189b`, reported on `claude/cloud-report/1189b`.
- **How it was built:** my round-1 commit (`9c77f6d`, which has none of the shared-project rule) replayed onto `fa9e47c`. The only conflict was `boundaries.tsv`, where I kept main's rows and my round-1 row. Your copy `38edb36` has the same tree as my round-2 `5f8388a`; this commit is that tree less the shared-project rule and the pair grid (`contested_duplicates`, `contested_targets`, `ReferenceFact`, the second walk, the explainer's duplicate message, and the three unit tests round 2 changed, which are back to `main`'s), plus the changes below. The second credit line is kept, as you asked.

Earlier rounds' reports follow below. Their shared-project material now belongs to `1189b`.

## The narrowed claim

There is one rule. Where `main` follows something the build lacks, the walk now follows less, or the contribution is inexact. Where the build references more than `main` follows, the walk keeps `main`'s edge and calls it inexact.

Round 1 broke this in two places, both found by the pair grid: `" true "` one step in (`main` follows nothing; round 1 followed the whole subtree), and `IncludeAssets=";"` (`main` follows the output alone; round 1 followed everything). The fix is `literal_ceiling`. It holds every edge to what the metadata allows read literally:

- a `ReferenceOutputAssembly` that MSBuild's `==` does not compare `true` allows nothing;
- an `IncludeAssets` that names no asset kind allows the target's own output alone, on an F# entry edge.

`compile_edge_kind` takes the meet of its answer and that ceiling, and is inexact wherever the ceiling cuts. The rest of round 1 only ever follows less than `main`, and stays: `DisableTransitiveProjectReferences`, `OutputItemType`, the escapes, the C# cases and NuGet's reading of `ReferenceOutputAssembly`.

**Held by a unit property,** `the_walk_follows_no_edge_the_literal_reading_does_not`. It covers 373,248 shapes: 9 `ReferenceOutputAssembly` spellings (padded, spaces, escaped, unknown); 9 spellings of each of the three asset lists (empty, `none`, escaped, non-ASCII, unknown); 4 `OutputItemType`s; every entry policy and non-entry; unmodelled metadata or not; F# or C#. The walk never follows an edge that `literal_edge` (main's reading of the same metadata, copied into the test module) does not. With the ceiling removed it fails, and so do the two pinned tests (`" true "` one step in now no edge and inexact; `IncludeAssets=";"` now `OutputOnly` and inexact).

## Not worse than `main` on any pair

I checked this before taking the pair grid out. The round-2 pair grid (three families, 864 cells: direct and transitive, direct twice, twice one step in) ran on this first half, with no cut targets, and on `origin/main` (a worktree with `inexact_references` made public there). Each run dumped every cell, and the two dumps were compared cell by cell:

| | `main` | first half |
|---|---|---|
| cells exact | 864 (`main` declines nothing here) | 321 |
| cells wrong | **317**: 134 fold something the build lacks; 183 claimed exact while folding less than the build | 60, all folding something the build lacks |
| by family | 114 direct and transitive, 113 direct twice, 90 twice one step in | 12, 24, 24 |

- **Cells where the first half follows more than `main`:** 0.
- **Cells exact in the first half that `main` calls inexact:** 0 (vacuously: `main` calls every cell exact).
- **The first half's 60 wrong cells** are all cells `main` also gets wrong, each followed no further than `main` follows. They are the shared-project cases, which the second half takes up.

An example of `main` alone being wrong: App → P with `ReferenceOutputAssembly="false"`, and App → Mid → P with `ReferenceOutputAssembly="on"`. `main` folds P and Q, exact, and the build has neither (NuGet refuses `on`). The first half fixes that through Mid's reference alone. `ReferenceOutputAssembly="false"` direct with a plain transitive reference is right on `main` (the build has P and Q), and the first half answers it the same way, exact.

## P3: the single grid's reach is read off the graph

`edge_grid_matches_msbuild` now takes our reach from the compile-closure graph the env is folded from (`graph_reach`: the target node, and its own reference's node, or a C# target's whole subtree), instead of composing edge labels. Exactness still comes from `inexact_references` for the entry and for Mid. The helper `GridReach::of` is gone.

## Cost proportional to the references

`render_inexact_reference` looks at its one reference (five field probes), and `deferrals` calls it once per inexact reference after one pass over the list. Nothing in the first half looks at the whole list per reference. The round-2 quadratic (the explainer recomputing the duplicates for each reference) left with the duplicate rule.

## Commands run and results (round 3, first half)

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git fetch origin main refs/reviews/claude/reference-contribution-is-the-builds-1189/2`. `38edb36`'s tree equals `5f8388a`'s.
2. `git checkout -B … origin/main`, `git cherry-pick 9c77f6d`: conflict in `boundaries.tsv` only, resolved as above.
3. Added `literal_ceiling`: `cargo test -p borzoi --lib -- workspace::tests project_deferral project_graph` gave **2 failures**, the two tests pinning the wider edges (`" true "` one step in; `IncludeAssets=";"`). I updated them to the capped, inexact answers, then 227 passed.
4. Added the literal-reading property: passed (373,248 shapes).
5. The pair grid (temporarily, with a per-cell dump) on the first half: 60 of 864 cells disagree with MSBuild (expected), 321 exact (251 s). On `origin/main` in a worktree: 317 wrong, 864 exact (224 s). The comparison is above.
6. **A stale artifact:** after the `main` worktree had built into the shared target directory, `cargo test -p borzoi --lib` here failed to compile (`no field output_item_type`) against a `borzoi-msbuild` artifact from the worktree. `cargo clean -p borzoi-msbuild` fixed it. The first-half grid run had finished before the worktree build, so it is not affected.
7. The mutation removing the ceiling fails `the_walk_follows_no_edge_the_literal_reading_does_not` and the two pinned tests.
8. `cargo fmt --check`: clean. `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **failed once** (`question_mark` in the test's copy of the literal classifier), fixed, then clean. `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-msbuild`: clean.
9. **The first long gate run was spoiled by the same shared target directory:** `cargo test -p borzoi` failed 6 library tests (hostile-name censuses looking for manifests under the deleted `main` worktree's path), because `borzoi-oracle-harness` artifacts from that worktree had been reused. I ran `cargo clean` on every workspace member (13 GB) and ran the whole gate again from clean artifacts. The results below are that run's.
10. `cargo clippy --workspace --all-targets --all-features -- -D warnings`: clean. `cargo test -p borzoi-oracle-harness hostile::`: 84 passed.
11. `cargo test -p borzoi-msbuild`: 1658 unit, 445 integration (45 ignored), 1 doctest passed.
12. `cargo test -p borzoi`: 1168 unit (2 ignored), 772 integration (29 ignored), doctests passed.
13. `reference_set_msbuild_diff::edge_grid_matches_msbuild` (ignored): passed. **1920 cells, 896 exact, 1024 declined, 476 of the declines following what the build has.** Round 1 had 920 exact and 500 such declines; the cap moved 24 cells, the `" true "`-one-step-in and `IncludeAssets=";"` ones, from exact to inexact.
14. `bash tools/ci/corpus-sweeps.sh msbuild lsp`: all 11 steps passed.
15. `origin/main` then moved one commit (`5041286`, `borzoi-assembly`'s PDB source checksums), and the rebase was clean. On the final head `8837cc3`:
    - passed: `cargo fmt --check`, workspace clippy, `cargo test -p borzoi -p borzoi-msbuild --lib` (1168 and 1658), `reference_set_msbuild_diff::` (24 passed, the grid ignored) and `hostile::` (84);
    - **not rerun on `8837cc3`:** the full integration suites and the sweeps, which last passed on `fa9e47c`, one commit earlier.

## Not checked (round 3, first half)

- Pairs are not claimed here. The pair grid's 60 first-half failures are `main`'s too; the second half answers them.
- The whole-project gate, for the same scope reason as before.
- The CI wiring of the single grid, which you have with the user. `ci.yml` and `corpus-sweeps.sh` are untouched.

---

# Round 2 (two references to one project; now the second half, `1189b`)

- Commit: `5f8388a` on `claude/reference-contribution-is-the-builds-1189`, one commit on `origin/main` `fa9e47c`. It replaces my round-1 commit `9c77f6d` there (pushed with a lease pinned to `9c77f6d`).
- Started from the coordinator's copy `380a5c2e0` (the parent of `refs/reviews/claude/reference-contribution-is-the-builds-1189/1`; its tree equals my round-1 commit `9c77f6d`), rebased on `origin/main`. The one conflict was in `crates/oracle-harness/src/hostile/boundaries.tsv`: main added a row for `references_refusals.rs`. I kept both rows in path order (`reference_set_msbuild_diff.rs` sorts first).
- Both review findings reproduce against real builds, and so does a third member of their class. The fix is the coordinator's rule: decline where a project is shared, and don't model NuGet's merge.
- I left `tools/ci/corpus-sweeps.sh` and `.github/workflows/ci.yml` alone, as asked.

The round-1 report follows below this section; where they differ, this section is current. The commit message's attribution now credits the model this session runs on (Opus 5.5) only, as asked.

## The findings, shown real

The new test `reference_set_msbuild_diff::edge_pair_grid_matches_msbuild` (`#[ignore]`d, about 4 to 7 minutes here) works as follows:

- **Cells.** It takes every ordered pair of twelve shapes: plain; `ReferenceOutputAssembly` `true`, `false`, `on` and `" true "`; `IncludeAssets="none"`; `IncludeAssets=";"`; `ExcludeAssets="compile"`; `PrivateAssets="all"`; `OutputItemType="Reference"`; `" true "` with `IncludeAssets="none"`; `false` with `OutputItemType="Reference"`. Each pair sits on two references that reach one F# or C# project `P<n>`, which has its own C# `Q<n>`.
- **Families**, each one real build of one entry over the same 288 targets:
  - `DirectAndTransitive`: App → P with the first shape, App → MidA plainly, MidA → P with the second.
  - `DirectTwice`: App → P twice, first shape first.
  - `TransitiveTwice`: App → MidC plainly, MidC → P twice.
- **Grading.** Our reach for each target is read off the compile-closure graph the env is folded from (the target node, and `Q<n>` or a C# target's subtree). A cell is exact when neither reference is inexact on its own and the target is neither a contested duplicate nor a contested target (`Workspace::contested_compile_targets`, `test-support`). The checks are as in the single grid: never more than `ReferencePath`, and exact means equal.

**Before the rule** (the rebased round-1 code with a stub that contests nothing): **90 of 864 cells unsound**. 467 cells claimed exact, and **56 of those were wrong**.

- **`DirectAndTransitive` (20):** a direct reference whose own output is off (`" true "`, alone or with `IncludeAssets="none"`) keeps the target's output off even when Mid references it. The build has `Q` and not `P`; we folded `P`. This is finding 1, which Codex stated as "Mid and not Lib"; the build also has Deep.
- **`DirectTwice` (30):** the first item decides. With `IncludeAssets="none"`, `ExcludeAssets="compile"` or `" true " IncludeAssets="none"` first and almost any second shape, the build has `P` and not `Q`, and we folded `Q`. This is finding 2.
- **`TransitiveTwice` (40):** the same class one step in, which the review did not name. Mid's first item decides what flows to App. The build has neither `P` nor `Q`, and we folded both.

**Is `main` already wrong with `ReferenceOutputAssembly="false"` on the direct edge and a plain transitive one?** No. The build has both `P` and `Q` (F# and C#), which is what `main` and the round-1 code fold, exactly. The new rule declines this cell: it follows nothing and calls the entry incomplete.

## The fix

The coordinator's rule, applied in two places:

- **Within one project** (`contested_duplicates`, used by `edges_of` and `ProjectEvaluation::inexact_references`): a target the project references more than once, not every time plainly, becomes one edge where the first reference stands. Its kind is the meet (no edge < `OutputOnly` < `Full`) of what each reference gives alone, and it is inexact. This runs on every node, so it covers both `DirectTwice` and `TransitiveTwice`. The explainer names such a reference ("another `<ProjectReference>` to the same project, which the build may read in its place").
- **Across the graph** (`contested_targets`, in `project_graph_impl`, compile closure only): each node now reports, for each of its kept references, its target, whether it is plain, and its edge alone (`ReferenceFact`, from every evaluation whose edges the node reports, all frameworks of a multi-targeted node included). Let D be the targets the entry references directly. For a target in D that a non-entry F# node also references, where that node is reached over `Full` edges (so its references flow), and not every one of those references is plain, the walk follows the meet of all of them. The walk runs a second time over the same node answers, with no new evaluation:
  - the entry's edge to that target is met with the cut, or dropped if the cut is no edge;
  - every other node's edge to the target is removed, so neither the target nor its subtree can come back by another route;
  - the entry is marked incomplete.

  The explainer does not see this case, like the other graph-level declines its docs list (added there).
- **"Plain"** (`is_plain_reference`) means no `ReferenceOutputAssembly`, `IncludeAssets`, `ExcludeAssets`, `PrivateAssets` or `OutputItemType`, and no unmodelled P2P metadata. Explicit `ReferenceOutputAssembly="true"` is not plain.

**Why we still fold nothing the build lacks.** I checked this against the grid, not by argument alone. The meet is at most what each reference gives on its own. In every cell the build referenced at least what the governing reference gives alone, and never less than the weakest reading:

- `" true "` direct + plain transitive gives no edge (the build has `Q`).
- `IncludeAssets="none"` then plain gives the output alone (the build has `P`).
- One step in, the meet of `none` and plain is no edge (the build has neither).

After the rule, all 864 cells pass, and none folds anything the build lacks.

## Exact cells, before and after

| Grid | Before | After |
|---|---|---|
| single references (1920 cells) | 920 exact, all right | 920 exact, all right (unchanged: each App references each target once) |
| pairs (864 cells) | 467 exact, 56 of them wrong; 90 unsound in all | **6 exact**, all right; 858 declined, of which 339 followed what the build has anyway |

**The plain diamonds stay exact**, all six:
- direct + transitive: App → P plainly and App → Mid → P plainly;
- direct twice: App → P plainly, twice;
- one step in: Mid → P plainly, twice;

each for an F# and a C# target. These are the shapes real projects have.

Everything else in the pair grid declines, including shapes the old code answered right. Among them are `ReferenceOutputAssembly="false"` direct + plain transitive, and `ExcludeAssets="compile"` direct + plain transitive (the old `compile_closure_excluded_target_reachable_transparently_keeps_subtree` probe), which the build answers "both" for. That is the price of not modelling NuGet's merge.

## Tests changed

Three unit tests pinned the old answers and now pin the decline:

- `compile_closure_excluded_target_reachable_transparently_keeps_subtree`, renamed `..._is_cut_to_its_output`: the build has the subtree, the walk now follows the output alone, and the entry is incomplete.
- `compile_closure_all_excluded_paths_keep_direct_output_only`, renamed `..._follow_what_every_reference_allows`: the build has C's output, and the walk now follows none of C.
- `an_entry_intersection_compares_each_target_by_its_strongest_edge`: its "blocked, then plain survives as `Full` and loses nothing" was **wrong**, since the pair grid shows the build gives the output and not the subtree. Both orders now expect incomplete.

The comment in the multi-framework intersection's `by_target` that said "the transparent one wins" for two references in one branch now says what is true: `edges_of` has already merged such references, unless both are plain.

New unit tests:
- `contested_targets_are_shared_with_a_followed_project` (hand-built graphs: plain diamond, flagged direct, flagged transitive, Mid reached only through its output);
- `contested_duplicates_are_shared_targets_with_a_flagged_reference` (with plainness pinned per metadatum, and `meet`);
- `a_target_referenced_twice_is_followed_as_far_as_both_allow` (real evaluations, both orders, entry and one step in);
- `a_flagged_duplicate_reference_is_reported` (explainer).

## Mutations (round 2)

| Mutation | Caught by |
|---|---|
| `contested_targets` finds nothing | `contested_targets_are_shared_with_a_followed_project`, both diamond tests |
| `contested_duplicates` finds nothing | `contested_duplicates_…`, `a_target_referenced_twice_…`, `an_entry_intersection_…`, `a_flagged_duplicate_reference_is_reported` |
| `edges_of` keeps duplicates as separate edges (still marked inexact) | `a_target_referenced_twice_is_followed_as_far_as_both_allow` |
| The second walk does not mark the entry incomplete | both diamond tests |
| The second walk keeps other nodes' edges to the cut target | `compile_closure_excluded_target_reachable_transparently_is_cut_to_its_output` |
| Plainness ignores `OutputItemType` | **survived** the unit tests at first. It is benign (an `OutputItemType` can only add the output), but the coordinator's rule says none of the metadata, so I added a per-metadatum pin of `is_plain_reference` |
| The whole rule removed | `edge_pair_grid_matches_msbuild`, 90 cells (the before-run) |

## Commands run (round 2) and results

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git fetch origin main refs/reviews/claude/reference-contribution-is-the-builds-1189/1`; `git checkout -B … 380a5c2`; `git rebase origin/main`: conflict in `boundaries.tsv`, resolved as above.
2. The pair grid on the rebased round-1 code with a stub accessor: **FAILED, 90 of 864 cells** (251 s). This is the reproduction.
3. `cargo test -p borzoi --lib -- workspace::tests project_deferral project_graph` with the rule:
   - **3 failures**, the three old diamond and duplicate tests above, which I updated;
   - then **1 failure** in my new deferral test (identical causes are deduplicated, so one cause, not two), which I fixed;
   - final: 231 passed, then the plainness pin passed.
4. `cargo test -p borzoi --test all reference_set_msbuild_diff:: -- --include-ignored`: 26 passed. The single grid gave 1920 cells, 920 exact; the pair grid gave 864 cells, 6 exact (489 s).
5. The mutation runs above.
6. `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **failed twice** (`too_many_arguments` on `resolve_node_uncached`, fixed by moving the facts sink into `NodeContext`; `manual_try_fold`; then an `unused_mut`), then clean.
7. `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-msbuild`: **failed** (public docs linking to private items), fixed by writing them as code spans; then clean.
8. Featureless `cargo clippy -p borzoi-msbuild --lib` and `cargo doc -p borzoi-msbuild`: clean. `cargo fmt --check`: clean.
9. `cargo test -p borzoi-oracle-harness hostile::`: 84 passed. `bash tools/ci/corpus-sweeps.test.sh`: passed.
10. `cargo test -p borzoi-msbuild`: 1658 unit, 445 integration (45 ignored), 1 doctest passed (about 27 minutes).
11. `cargo test -p borzoi`: 1171 unit (2 ignored), 772 integration (30 ignored), doctests passed.
12. `bash tools/ci/corpus-sweeps.sh msbuild lsp`: all 11 steps passed, exit 0. The grids are not steps, since the CI wiring was left alone.
13. Both grids again on the final code (`--ignored reference_set_msbuild_diff::edge_`): both passed. The single grid gave 1920 cells, 920 exact; the pair grid gave 864 cells, 6 exact, with 339 of the declines following what the build has (472 s).
14. `origin/main` then moved one commit (`a349e07`, print-wire: `cst` tests, a new crate, and four `boundaries.tsv` rows). The rebase onto it was clean. On the rebased head: `cargo fmt --check`, workspace clippy, `hostile::` and `cargo test -p borzoi-msbuild` / `-p borzoi` passed again (unit and integration, the same counts).
15. `origin/main` moved once more (`fa9e47c`: the oracle-harness git helper and one `borzoi-msbuild` test, none of the files this change touches). The rebase was clean. On the final head `5f8388a`:
    - passed: `cargo fmt --check`, workspace clippy, `cargo test -p borzoi -p borzoi-msbuild --lib` (1171 and 1658), `reference_set_msbuild_diff::` (24 passed, the 2 grids ignored) and `hostile::` (84);
    - **not rerun on `5f8388a`:** the full integration suites and the sweeps, which last passed on `a349e07`, one commit earlier. Neither the grids nor anything else this change touches differs between the two.

## Not checked (round 2)

- Two projects other than the entry referencing one target with different metadata (for example Mid1 → P with `PrivateAssets="all"` and Mid2 → P plainly). The walk takes the union; neither grid crosses it.
- A shared target whose transitive path runs through a C# project: the walk cannot see inside C#, so it cannot see that contest.
- The whole-project gate, for the reason in round 1. Plain diamonds stay exact, so I expect the corpus to keep its answers unless a corpus project references a shared project with metadata. I have not looked.
- The CI wiring of the two grids, which the coordinator is taking up.

---

# Round 1: a project reference's contribution is exact only where it is the build's

- Commit: `9c77f6d` on `claude/reference-contribution-is-the-builds-1189`, one commit on `origin/main` `a143e35` (re-fetched just before the push; it had not moved).
- Source: `b3e75361a`. The branch the brief names, `claude/a-project-reference-s-contribution-1189`, is no longer on `origin`; the commit was reachable through `refs/reviews/claude/a-project-reference-s-contribution-1189/1`, whose recorded head it is.
- Both Codex findings reproduce against real MSBuild on the port and are fixed. A real-build grid finds the rest of each finding's class and passes on the fix. Nothing needed a chain of special cases: finding 1 is one entry-level input to the classifier, and finding 2 is one decline rule for every metadatum NuGet's restore reads.

## Conflicts and porting

- `crates/lsp/tests/all/reference_set_msbuild_diff.rs` conflicted. Since the commit was written, `main` (a6bf9e4, #1531) compares `Reference`s (the identity plus, for a file, its canonical path) instead of bare `ManifestIdentity`s. It also replaced `our_reference_identities`/`both_reference_identities` with `our_reference_dlls`/`our_references`/`both_references`. I kept main's comparison and moved the commit's new fixtures (`fsharp_reference_output_assembly_vocabulary_matches_msbuild`'s new half, `fsharp_output_item_type_matches_msbuild`) onto `both_references`. Their `starts_with("PadDeep,")` checks still hold against `Reference`'s display form, which starts with the identity. I kept the commit's `server_workspace()` helper.
- Two API changes on main that applied cleanly but didn't compile: `project_graph_with_producer_tfms` now takes a `DatedObserver` (f34fcc4, #1768), and `crates/lsp/clippy.toml` bans a bare `Observer::new`. The two new fixtures now pass `&workspace.reads_begin()`.
- Does the argument still hold on today's main? Main moved 91 commits past the commit's base `c43e37f`. Those touching the graph, the deferral explainer, `item_pass.rs` or `semantic.rs` are f34fcc4, 8d072e9, 6e70d18, 67ec3d1, a1538e2, 9001a25, 19409b5 (a C# reference of unknown platform is left unread), 8915ead, 631de10, c3dd7a9 (no cycle through an edge only some frameworks take), 604a6e7, fe97f7e and 3ba7aad. None changes what `compile_edge_kind` decides or how `GraphRefTargets` treats a C# node (still the sidecar's whole-subtree expansion, which the "output alone of a C# entry edge has no edge" rule relies on). The check is empirical, not by reading: the whole of `reference_set_msbuild_diff` and the new grid run against today's main with real builds.

## The conditions that decide whether a reference reaches `ReferencePath`

Read from SDK 10.0.401's `Microsoft.Common.CurrentVersion.targets`,
`Microsoft.PackageDependencyResolution.targets`, `Microsoft.Managed.After.targets` and
`NuGet.targets` (the NuGet tasks themselves are compiled, so their behaviour was probed, not
read). "Reads" = the classifier models it; "declines" = it answers inexact; "misses" = it
neither models nor declines.

### The common targets (direct output of each `ProjectReference` the entry holds at `ResolveProjectReferences`)

| # | Condition | Where | Classifier |
|---|---|---|---|
| C1 | The item exists at `ResolveProjectReferences`: `Include`/`Exclude`/`Condition`, `Update`/`Remove`, `ItemDefinitionGroup` defaults | evaluation | reads, through the evaluator's reference-list verdict (withheld or incomplete lists decline). Items a user `<Target>` adds at build time: misses (the LSP's general boundary: it sees evaluation, not targets) |
| C2 | The project file exists (`Exists('%(Identity)')`, else MSB9008 and no output) | `_SplitProjectReferencesByFileExistence` | reads (graph `NotFound`) |
| C3 | `BuildReference == 'true'` (empty defaults to `true`) | both `MSBuild` calls in `ResolveProjectReferences` | declines (unmodelled metadata) |
| C4 | `ReferenceOutputAssembly == 'true'` (empty defaults to `true`; MSBuild `==`, boolean-aware, untrimmed, one unescape) | `_ResolvedProjectReferencePaths` output | reads (`msbuild_boolean`) |
| C5 | `OutputItemType` (the output also goes into that item type; `Reference` reaches RAR) | `ResolveProjectReferences` second output | reads: absent/`Analyzer` inert, anything else declines |
| C6 | `Targets`, `SetConfiguration`/`SetPlatform`/`SetTargetFramework`, `AdditionalProperties`, `UndefineProperties`, `GlobalPropertiesToRemove`, `SkipGetTargetFrameworkProperties` (another build or target of the project) | `ResolveProjectReferences`, `_GetProjectReferenceTargetFrameworkProperties` | declines (unmodelled metadata) |
| C7 | `.esproj` defaults `ReferenceOutputAssembly` to `false`; `.vcxproj`/`.nativeproj` skip TFM negotiation | `IgnoreJavaScriptOutputAssembly`, `_GetProjectReferenceTargetFrameworkProperties` | not F#/C#: the graph reports `UnsupportedKind` and folds nothing |
| C8 | `DesignTimeBuild == 'true'` keeps the output whatever `ReferenceOutputAssembly` says | `ResolveProjectReferences` | out of domain (the served build is not a design-time build) |
| C9 | `ResolveableAssembly == 'false'` on an item the target returns | `ResolveProjectReferences` | misses (set by the referenced project's own targets; nothing in the SDK sets it for F#/C# libraries) |
| C10 | TFM negotiation (`GetTargetFrameworks`, nearest framework) | `_GetProjectReferenceTargetFrameworkProperties` | reads elsewhere (the graph's `NodeTfm`), not the classifier |
| C11 | `ResolveAssemblyReference` and conflict resolution (same simple name, unresolvable file) | `ResolveAssemblyReferences`, `_HandlePackageFileConflicts` | outside the classifier; pinned by `fsharp_same_name_conflict_keeps_both_sides_matches_msbuild` and `a_copy_of_the_right_assembly_elsewhere_diverges` |
| C12 | `InvalidProjectReferences` (a referenced project's target platform version above the entry's), only when `FindInvalidProjectReferences` is `true` | `FindInvalidProjectReferences` | misses (off by default; platform-versioned projects only) |

### The SDK (which transitive projects become the entry's own `ProjectReference` items)

| # | Condition | Where | Classifier |
|---|---|---|---|
| S1 | The entry's `DisableTransitiveProjectReferences` compares `true` (target condition `!= 'true'`; `ResolvePackageAssets` takes it as a boolean) | `IncludeTransitiveProjectReferences`, `ResolvePackageAssets` | **was missed (finding 1); now reads**: unset/empty/false → included, MSBuild-true → disabled, any other value or an untrusted read → declines |
| S2 | The entry's assets file lists the project (restore graph membership) | `ResolvePackageAssets` → `_TransitiveProjectReferences` | reads (the walk over evaluated references, with S3–S5) |
| S3 | Transitive items inherit the entry's `ProjectReference` `ItemDefinitionGroup` defaults | MSBuild item creation inside a target | declines (an edge-affecting default withholds the list) |
| S4 | `ResolvePackageDependenciesForBuild` runs (not design-time, or assets file exists) | condition | out of domain (served build) |
| S5 | `AddTransitiveProjectReferencesInStaticGraph` | `Microsoft.Managed.After.targets` | out of domain (only `-graph` builds) |

### NuGet's restore (what the restore graph carries through each edge)

| # | Condition | Where | Classifier |
|---|---|---|---|
| N1 | `ReferenceOutputAssembly`, trimmed, empty or `true` in any case, keeps the edge in the restore graph | `GetRestoreProjectReferencesTask` | reads; non-ASCII/control and (now) residual escapes decline. The grid shows this metadatum is *not* decoded twice (`%2574rue` keeps Deep off); declining there costs nothing real |
| N2 | `IncludeAssets` / `ExcludeAssets` / `PrivateAssets` (`compile` or `all`), each decoded once more by the restore | restore graph items → `RestoreTask` | reads; an empty list (`;`) is the default; non-ASCII and (now) **residual escapes decline (finding 2)** |
| N3 | `PrivateAssets` applies only to the owner's consumers (not on the entry's own edge); default `contentfiles;analyzers;build` | NuGet dependency flags | reads |
| N4 | `ExcludeAssets=compile` on an entry edge cuts the whole subtree below it, not the target's own output | NuGet flags + C4 | reads (`OutputOnly`) |
| N5 | The same project reached by two edges with different flags (diamond) | NuGet's flag merge + graph walk | the graph's "transparently reachable keeps its subtree" rule; probed two diamonds by hand (App→Mid→Lib plus App→Lib `ExcludeAssets=compile`, and the mirror): both build Deep, as the walk folds. Not crossed in the grid |
| N6 | `RestoreRecursive=false` on the entry | `_GenerateRestoreGraph` | probed by hand: on a tree whose projects are restored, the full closure still reaches the entry (Mid, Lib, Deep), as the classifier says. An unrestored tree fails to build (NETSDK1004), outside the oracle's domain |
| N7 | `RestoreUseStaticGraphEvaluation`, a referenced project that is not `PackageReference`-style | restore | misses (not probed) |

## The findings, shown real, then fixed

### The grid (the test that holds the classifier to real builds)

`reference_set_msbuild_diff::edge_grid_matches_msbuild` is `#[ignore]`d (about 5.5 minutes here).

- **Cells.** Each cell is one `<ProjectReference>` shape. The grid crosses six `ReferenceOutputAssembly` spellings (absent, `true`, `false`, `on`, `" true "`, `%2574rue`) with ten other metadata rows (none; `IncludeAssets` `;`, `runtime` and `co%256dpile`; `ExcludeAssets` `compile` and `co%256dpile`; `PrivateAssets` `all` and `co%256dpile`; `IncludeAssets=";"` with `ExcludeAssets="co%256dpile"`, the finding's own example; `BuildReference="false"`), two `OutputItemType`s (absent, `Reference`) and an F# or C# target `L<n>`. That makes 240 shapes, each with its own C# `D<n>`.
- **Positions.** Each shape is graded on the entry's own edge (`EntryN` references every `L<n>`) and one step in (`TransitiveN` → `Mid` → every `L<n>`). Each position runs under four values of the entry's `DisableTransitiveProjectReferences` (absent, `true`, `false`, `on`), giving 1920 cells.
- **Grading.** One real `dotnet msbuild -restore -t:Build -getItem:ReferencePath` of each of the 8 entries gives the build's answer for every cell: is `L<n>` on `ReferencePath`, and is `D<n>`? Our answer per cell is the compile-closure graph's edge kind and `ProjectEvaluation::inexact_references` (made `pub` for this), composed through `Mid` for the transitive position.
- **Checks.** What we fold through a cell is never more than the build references (sound), and an exact cell equals it.

### Before and after

On the port before the fix, **340 of 1920 cells fail** (796 exact, 1124 declined):
- **Finding 1, `DisableTransitiveProjectReferences` = `true` and `on`:** every cell we followed as `Full` is unsound, on both positions, F# and C# targets. On the entry's own edge we fold `D<n>`, which the build lacks; one step in we fold `L<n>` and `D<n>`, and the build has neither. This is the finding's class at its whole width, not only Codex's `" true "` example.
- **Finding 2, residual escapes:** `ExcludeAssets="co%256dpile"` is unsound, on both positions, including Codex's `IncludeAssets=";" ExcludeAssets="co%256dpile"`. `PrivateAssets="co%256dpile"` is unsound one step in. `IncludeAssets="co%256dpile"` is "exact but wrong" (we drop what the restore keeps).
- `ReferenceOutputAssembly="%2574rue"` is **not** misread: the build keeps `D<n>` off. So `GetRestoreProjectReferencesTask` reads that metadatum once-decoded, and the asset lists are what the restore decodes a second time.

After the fix all 1920 cells pass, 920 exact and 1000 declined. In 500 of the declined cells, the edge followed was already the build's (the run is in both the sweep run and the group run below).

### The fix

- **Finding 1.** `compile_edge_kind` takes an `EdgeOwner` instead of `is_entry`. An entry's edges carry `TransitiveReferences`, read from the entry's own evaluation by `ParsedProject::property("DisableTransitiveProjectReferences")`, so each inner build of a multi-targeted entry reads its own. Unset, empty or MSBuild-false is `Included`, MSBuild-true is `Disabled`, and anything else (not an MSBuild boolean, `UnsetInexact`, `Untrusted`) is `Unknown`, which ranges over both. With transitive references disabled, an F# entry edge is an exact `OutputOnly` and a C# one has no edge and is inexact. Non-entry edges need no policy: the walk reaches them only through a `Full` entry edge, and no entry edge is `Full` unless the policy is `Included`.
- **Finding 2.** `holds_escape` (a `%` and two hex digits left after evaluation) makes NuGet's reading unknown for every metadatum the restore reads: the three asset lists and `ReferenceOutputAssembly`. That last one is not needed (see above) but costs nothing real; the brief prefers declining to modelling.
- **Explainer.** `render_inexact_reference` takes the owner and names the two new causes: an asset list holding "an escape NuGet's restore decodes again", and "the project's DisableTransitiveProjectReferences, which borzoi cannot read". As before, each is named only where clearing it would change the verdict.
- **Unit model.** The reference-model property in `workspace.rs` gains the restore's second decoding of asset lists, an escaped value of each, and the four owners, for 96,768 shapes. Its must-exact clause exempts a shape that reads an escape, which is a decline by design. New unit tests cover the policy's reading of the property, the policy's bound on edges, escapes, and the explainer's two new phrases.

### Hostile-input table

`boundaries.tsv` gets a `not-applicable` row for `reference_set_msbuild_diff.rs`, naming the grid's own dimensions. A reviewer may prefer the grid to draw from a hostile `value` alphabet. The library's current value alphabet is compiler command-line injections, which do not reach this classifier, so I did not invent a new dimension.

### Not wired into CI (needs the coordinator)

I added a `reference-edge-grid` step to `tools/ci/corpus-sweeps.sh` and ran the sweeps with it. Then `tools/ci/corpus-sweeps.test.sh` failed ("ci.yml runs every step once, from its crate's job"), because the step needs a `run: bash tools/ci/corpus-sweeps.sh reference-edge-grid` line in `ci.yml`'s `test-lsp-sweeps` job, and the brief forbids editing workflows. So I reverted the step: the committed grid is an `#[ignore]`d test that no CI job runs yet. To wire it in, add both the `corpus-sweeps.sh` entry (`"lsp reference-edge-grid"`, `reference-edge-grid) ignored --test all reference_set_msbuild_diff::edge_grid_matches_msbuild ;;`) and the `ci.yml` line.

## What the declines cost

- **In the grid:** declined cells went from 1124 to 1000, because `DisableTransitiveProjectReferences=true`/`on` F# entry cells are now exact `OutputOnly`. The new declines are the residual-escape cells, including `ReferenceOutputAssembly="%2574rue"` (previously exact and right: no edge) and escaped lists whose decoding would not have changed the answer, plus `Unknown` policies (no grid cell; the unit tests cover it). The run prints totals, not a per-cell before/after diff, so I can't give the exact count of cells that were right-and-exact before and decline now.
- **In real projects: not measured.** The project corpus (`nix/project-corpus.json`, 6 projects) is cloned from other GitHub repositories, which this session's scope forbids reading, and `../fsharp` is not checked out here. Among the 71 project files I can reach (borzoi's own fixtures, 10 `<ProjectReference>` elements), neither trigger occurs. On an ordinary SDK project `DisableTransitiveProjectReferences` reads as `Unset`: the 24 real-build fixtures, which include transitive chains, still match exactly, and every grid cell under an absent property passes. A walk that latches opacity would read it `UnsetInexact` and lose its entry edges' subtrees, but such a walk already withholds its reference list.

## Mutations

| Mutation | Caught by |
|---|---|
| The policy reads MSBuild-true as `Included` | `transitive_policy_reads_the_property_as_msbuild_does`, `the_entrys_transitive_policy_and_escaped_asset_lists_are_reported` |
| `holds_escape` always false | `values_the_restore_decodes_again_are_inexact`, `compile_contribution_is_sound_and_exact_against_the_reference_model`, the explainer test |
| The classifier ignores the policy (`Disabled`/`Unknown` act as included) | `the_entrys_transitive_policy_bounds_its_edges`, the reference-model property, the explainer test |
| Asset lists ignore escapes (`ReferenceOutputAssembly` still declines) | `values_the_restore_decodes_again_are_inexact`, the reference-model property, the explainer test |
| The graph walk (`edges_of`) ignores the entry's policy, the unit tests' blind spot | `edge_grid_matches_msbuild`: 112 of 1920 cells fail |
| The whole fix undone (the port as it stood) | `edge_grid_matches_msbuild`: 340 cells fail |

## Commands run and results

All under `nix develop --command …`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. Four cores, 15 GB.

1. `git fetch origin main claude/cloud-brief`; `git fetch origin claude/a-project-reference-s-contribution-1189`: **failed** (branch gone); `git fetch origin refs/reviews/claude/a-project-reference-s-contribution-1189/1` gave `b3e75361a`.
2. `git checkout -b claude/reference-contribution-is-the-builds-1189 origin/main`; pushed empty.
3. `git cherry-pick b3e75361a`: one conflict (above), resolved; `cargo build -p borzoi --tests`: OK after the `reads_begin` fix.
4. `cargo test -p borzoi --test all reference_set_msbuild_diff::` on the port: 24 passed (85 s).
5. The grid on the port: **FAILED, 340 of 1920 cells** (324 s). This is the reproduction.
6. `cargo test -p borzoi --lib -- workspace::tests project_deferral`: **one failure from my own new test's wrong expectation** (`%74rue` on an entry edge is inexact, not exact `None`, once NuGet's reading declines), which I corrected. Then 211 passed.
7. `cargo test -p borzoi --test all reference_set_msbuild_diff:: -- --include-ignored`: 25 passed, the grid included (383 s).
8. Four mutation runs of the unit tests (above), each failing as listed, file restored.
9. `cargo fmt`, then `cargo fmt --check`: clean.
10. `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **first failed** (`needless_borrows_for_generic_args` in my new deferral test), fixed; then clean. Rerun clean after the last edit.
11. `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless): clean.
12. `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items`: clean. `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-msbuild`: clean.
13. `cargo test -p borzoi-msbuild`: 1658 unit, 445 integration (45 ignored), 1 doctest passed (21.5 min).
14. `cargo test -p borzoi`: 1167 unit (2 ignored), 771 integration (29 ignored), doctests passed.
15. `bash tools/ci/corpus-sweeps.sh msbuild lsp` (with the then-present `reference-edge-grid` step): every step passed, exit 0 (21.5 min). The msbuild corpus diff reported `divergences=0`, and the grid reported 1920 graded, 920 exact.
16. `bash tools/ci/corpus-sweeps.test.sh`: **failed** with the new step (above), passed with it reverted.
17. `cargo test -p borzoi-oracle-harness hostile::`: 84 passed (with the new table row).
18. The `edges_of` wiring mutation against the grid: **FAILED, 112 cells** (expected), file restored.
19. Hand probes on SDK 10.0.401 (scratch fixtures):
    - `RestoreRecursive=false` on an unrestored tree: build failed with NETSDK1004 (out of domain). On a tree with the children restored: Mid, Lib and Deep, as the classifier says.
    - Diamond App→Mid→Lib→Deep with App→Lib `ExcludeAssets=compile`: Deep, Lib, Mid.
    - The mirror diamond (App→Mid `ExcludeAssets=compile`, App→Lib plain): Deep, Lib, Mid.

## Not checked

- The whole-project gate (`tools/ci/project-corpus-gate.sh`): its corpus is clones of other GitHub repositories, outside this session's scope. CI's `corpus-diff` job will run it. The change can move what the LSP answers for a project with `DisableTransitiveProjectReferences` or an escaped asset list; I expect no corpus project has either, but I haven't looked.
- `cargo test` on the whole workspace (I ran `borzoi`, `borzoi-msbuild` and `borzoi-oracle-harness hostile::`), and the `cst`/`sema`/`nuget` sweeps (not touched).
- macOS. Everything ran on Linux, and no manifest moved.
- Conditions marked "misses" in the table (C9, C12, N7), the `DisableTransitiveProjectReferences` values `" true "` and `1` against a real build (we decline them), and diamonds in the grid (hand-probed only).
- The overnight commit's own "left out" item still stands: a whitespace-only child element `<ReferenceOutputAssembly>&#32;</ReferenceOutputAssembly>` is read as empty and answered as an exact `Full` (#1189 item 11).

## For the reviewer

- The CI wiring of the grid (above).
- `ProjectEvaluation::inexact_references` is now `pub`, used only by the grid.
- `ReferenceOutputAssembly` declines on a residual escape even though the grid shows NuGet reads it once-decoded. Dropping that decline would be modelling on the evidence of one spelling; I kept the decline.
- `EdgeOwner::Transitive` carries no policy. That is correct only because the walk reaches non-entry edges through `Full` entry edges alone, and only `Included` produces those. The doc comment says so; the grid's `TransitiveN` cells with `DisableTransitiveProjectReferences=true`/`on` pin it.
