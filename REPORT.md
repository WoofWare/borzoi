# Report: #1189, a project reference's contribution is exact only where it is the build's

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
