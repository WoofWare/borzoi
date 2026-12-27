# Report: #2032, a C# reference's build is chosen by what each build targets

- **Commit:** `d258d42` on `claude/producer-framework-is-the-builds-2032`, one commit on `origin/main` `ea75dce`. There was no overnight commit; this change is new.
- **Report branch:** `claude/cloud-report/2032`.

## Reproduced first, through the path in use

The fixture is an F# App (`net10.0-windows`) referencing a C# Lib (`net10.0;net10.0-windows`) whose Windows build sets its platform version.

- **The issue's own example can't happen.** For Windows, the SDK replaces any `TargetPlatformVersion` below 10.0 with the version in the framework name (`Microsoft.NET.TargetFrameworkInference.targets`, line 80). Line 67 also resets it whenever `TargetPlatformIdentifier` is empty. So "Windows build at 8.0" comes out as 7.0. With the identifier and `10.0.19041.0` set, the Windows build targets `net10.0-windows10.0.19041`.
- **SDK 10.0.401, restored against nuget.org for the Windows ref pack:**
  - App's `project.frameworks`: `net10.0-windows` → `net10.0-windows7.0`.
  - Lib's: `net10.0` → `net10.0`, and `net10.0-windows` → `net10.0-windows10.0.19041`.
  - MSBuild (`-t:PrepareProjectReferences -getItem:_MSBuildProjectReferenceExistent`) gives `NearestTargetFramework` `net10.0`.
  - Main's `resolve_transitive_project_tfms(App, "net10.0-windows")` named Lib `net10.0-windows`. Wrong, as the issue says. With this change it names `net10.0`.
- **The same with `browser`, which restores offline.** App `net10.0-browser` (1.0) and Lib `net10.0;net10.0-browser` (browser build at 2.0): MSBuild chooses `net10.0`. The grid uses this platform.
- **SDK 8.0.131 writes the assets file differently.** `project.frameworks` is keyed by the effective framework (`net8.0-windows10.0.19041`), with the alias in `targetAlias`. On SDK 10 it is keyed by alias, with the effective framework in `framework`. Both shapes are read, and a unit test holds them to the same reading.

## What is claimed

A project's build is named only where both sides' assets files decide it as NuGet does. Everything else is left out of the map, and the sidecar refuses a closure with a project left out (`MissingProjectTfm`), so the reference reads as unread.

- **Each project's builds** are (alias, effective framework) pairs, read off its own assets file.
- **The choice** is `borzoi_nuget::NuGetFramework::get_nearest`, which `framework_diff` holds to NuGet's `GetNearest` over a corpus that includes platform frameworks. Both sides' frameworks must be inside `is_resolver_project_framework`, the envelope where its compatibility is exact. No other build of the producer may target a framework interchangeable with the chosen one, or the framework wouldn't decide the alias.
- **Deeper projects.** The walk goes from the top through each build's own `targets` entry, which lists its transitive references too; the SDK makes those references of the build (`IncludeTransitiveProjectReferences`). A project is named only where every build that references it is named and chooses the same build. MSBuild builds a project once for each different choice, and the sidecar emits only one.
- **Agreement with the top's restore.** Where the top's restore recorded a project, its recorded framework must match the chosen build's.
- **No fallback.** The fallback that built the entry's recorded base framework, for an entry with no platform, is gone. It named a framework rather than an alias, and it fired exactly where the decision declined.

## The grid, against real builds

`producer_framework_msbuild_diff`, offline, with every platform `browser`.

**Consumers** (F#, one build each):
- `net10.0`;
- `net8.0`;
- `net10.0-browser` at its default platform version (1.0);
- `net10.0-browser` with `TargetPlatformVersion` 3.0;
- `net8.0-browser`;
- a custom alias `app` (`.NETCoreApp` 10.0, browser 2.0).

**Producer builds**, combined into every producer of one to *k* builds with distinct aliases (one build written as `<TargetFramework>`):
- `net8.0`, `net10.0`, `netstandard2.0`;
- `net10.0-browser` at its default and with 2.0 set;
- `net8.0-browser`;
- a custom alias `banana` (`.NETCoreApp` 10.0);
- `NET8.0` in upper case.

**Method.** Each consumer references every producer.
1. A first restore shows which references NuGet finds no build of (`Unsupported`). For those we must name nothing; MSBuild refuses the build.
2. The rest are restored again and asked of `PrepareProjectReferences` (`NearestTargetFramework`).

**Results.**

| Run | Cells graded | Named, all MSBuild's | Declined | Wrong | Incompatible, named by none |
|---|---|---|---|---|---|
| Ordinary suite (up to two builds) | 172 | 171 | 1 | 0 | 32 |
| Whole grid, ignored (up to three builds) | 414 | 407 | 7 | 0 | 54 |

Every decline is a producer with both `net10.0` and `banana`: two aliases for one framework. MSBuild takes `net10.0` there; the framework doesn't decide the alias, so we decline.

**Further in:** `a_project_further_in_is_named_only_where_every_build_takes_the_same_one` sets up App (browser 1.0) → Mid (`net10.0;net10.0-browser`@2.0) → Deep, using real builds of App and of Mid's `net10.0`.
- With Deep `net10.0;net10.0-browser`, MSBuild builds Deep as both, and we name none.
- With Deep `net10.0` only, MSBuild builds it once and we name it `net10.0`.

**`SetTargetFramework`:** `set_target_framework_is_never_folded`.
- A real build of App (`net10.0`) with `SetTargetFramework="TargetFramework=net8.0"` builds Lib's `net8.0`.
- The restore records `net10.0`, so the assets files can't show the metadata, and the walk names `net10.0`.
- The LSP's graph doesn't follow such a reference (`compile_edge_kind` gives it no edge), which the test checks against the real build.

**Mutations**, each restored:

| Mutation | Result |
|---|---|
| Compare aliases, not effective frameworks (the issue's bug) | 1 cell wrong in the pairs grid |
| Drop the interchangeable-alias check | 1 wrong: a twin named as the alias MSBuild doesn't take |
| Name a project from any one referencer's vote | the chain test fails: "MSBuild builds Deep as each of [net10.0, net10.0-browser], and we name one" |

## Against main: what declining costs

**Main on the same whole grid names nothing** (414 cells, all declined, 0 named). Its recovery is all or nothing per consumer: one producer it can't place (`RestoreMismatch`) empties the map. With about 80 producers per consumer, one always fails.

**Main per reference.** To compare cell by cell, I replayed main's `pick_producer_tfm` rule, offline in Python (`main_model.py`, not a run of main), on the whole grid's own assets files, as if each reference stood alone:

| Per reference | Right | Declined | Wrong |
|---|---|---|---|
| Main (model) | 252 | 138 | 24 |
| This change | 407 | 7 | 0 |

- **Main's 24 wrong cells** are the issue's shape both ways round. A browser consumer is given the producer's browser build at 2.0 where MSBuild takes the plain one. The custom-alias consumer `app`, which really targets browser 2.0, is given the plain build where MSBuild takes the browser one.
- **The 7 cells main got right and this change declines** are the `net10.0` + `banana` twins. Main matched the alias by luck there.
- **Ordinary single-platform cells:** consumer and every producer build with no platform and a standard alias (`net8.0`, `net10.0`, `netstandard2.0`). All 13 are right under both. These projects lose nothing.

**The one place this declines more than main outside the grid** is a C# reference whose own `obj/project.assets.json` is missing. Main built it at the entry's recorded base framework (for an entry with no platform); now it isn't built. A restore of the entry is recursive, so it doesn't leave this. Our own entry-only restore does, but there #2029 already clears the maps, so main had no fallback either. Three tests built on that shape; their fixtures now restore the producer too:
- `csharp_references_opted_into_drive_the_sidecar`;
- `changing_the_csharp_references_option_drops_cached_envs`;
- `host_launcher::every_layout`. The first gate run found this one: with the producer unrestored, the sidecar was never started.

The case is pinned by `resolve_transitive_project_tfms_leaves_out_a_producer_with_no_assets`, and by `a_reference_is_built_only_as_its_decided_build`, row 1. I judged this not to be an ordinary project, so I didn't stop. Say if you see it otherwise.

## Tests changed, and why

- **`closure.rs`:** its tests pinned `pick_producer_tfm`'s alias matching (suffix match, bare fallback gated by platform family) and the old signature. They are replaced by:
  - tests of the choice (the issue's shape, aliases as names only, NuGet's nearest, declines);
  - tests of the two assets shapes;
  - tests of the walk (decided through the referencer, a project chosen apart left out, unreadable and stale ones left out, an unknown top build an error);
  - a property: a named build is compatible, and no other build is interchangeable with it.
- **`tfm.rs`:** `split_platform` and `platform_family` had no other user, and go with their tests.
- **`mod.rs` resolver tests:**
  - keys now resolve `..` by their text (path spelling only);
  - a missing producer assets file leaves the producer out instead of erroring;
  - the multi-hop A→B→C test pinned C as `net8.0-windows`, from an experiment showing MSBuild builds C twice. It now pins C left out. Its fixture had also never recorded B's reference to C, so the A→B→C it describes wasn't in the data; B's file now records it.
- **`semantic.rs`:** the fallback test becomes `a_reference_is_built_only_as_its_decided_build`. The read-set soundness test now seeds the producers' decided builds, so restoring the unrestored producer still moves the plan.

## Not claimed, or left for you

- **`SetTargetFramework`, and the other `Set*`/`AdditionalProperties` metadata, on a reference *inside* a C# project.** Neither the assets files nor our evaluator (which treats a `.csproj` as a leaf) see it, and the restore records NuGet's own choice there. Main has the same blind spot. Closing it means evaluating the C# projects' `<ProjectReference>` items. That is a separate change, and I'd file an issue rather than widen this one.
- **AssetTargetFallback.** A `net4x` producer that MSBuild takes for a .NET consumer only through fallback is declined: `get_nearest` finds no compatible build.
- **#2029** (our own restore clears these maps) is untouched. The fix doesn't fall out of this one: our restore is entry-only, so the producers' own assets files are still what decides.
- I haven't run the Windows platform in the grid (needs a feed), RID-specific targets, macOS, or the whole-project gate.

## Commands

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/producer-framework-is-the-builds-2032 origin/main` (`2834e28`), pushed empty.
2. Scratchpad repros: `dotnet restore` and `dotnet msbuild -t:PrepareProjectReferences -getItem:_MSBuildProjectReferenceExistent`, with these outcomes:
   - the Windows case: the restore against the devshell's sources failed (NU1101, no `Microsoft.WindowsDesktop.App.Ref`), so I restored with `--source https://api.nuget.org/v3/index.json` into a scratch `NUGET_PACKAGES`;
   - `TargetPlatformVersion` 8.0 came out as 7.0; with 10.0.19041.0 set alone it still did; with the identifier also set it took;
   - the same Windows case on SDK 8.0.131;
   - a `SetTargetFramework` probe, a `banana` alias, a single-framework producer and an incompatible reference (NU1201, recorded `Unsupported,Version=v0.0`).
3. A temporary ignored test calling `resolve_transitive_project_tfms` on the real Windows restore: `net10.0-windows` before, `net10.0` after. It was removed before commit.
4. `cargo test -p borzoi --lib -- project_assets`: 85 passed. The whole lib: 1181 passed and 2 failed (the producer-without-assets fixture above), then all passed.
5. The grid: pairs 172/171/1/32 (40 s); whole grid 414/407/7/54 (77 s); the chain test; the `SetTargetFramework` test; the three mutations.
6. The whole grid on main (a detached checkout of `2834e28` with the test file copied in): 414 declined, 0 named, failing only the grid's check that something was named. Then the offline model of main above.
7. The first gate run, on `4416780`, was cut short by a container restart, after three failures:
   - the docs: the public docs of `closure` and `transitive_project_tfms` linked to the private `nearest_alias`;
   - `host_launcher::every_layout`, for the fixture above;
   - `cargo test -p borzoi` as a whole, which failed only on that test (lib 1179 passed; `tests/all` 789 passed, 1 failed).

   Every other step passed: fmt, workspace clippy, `hostile::` and the whole grid.
   Both were fixed, then the commit rebased onto `ea75dce` (#1584) with no conflict.
8. The gate on `d258d42`, all passing:
   - `cargo fmt --check`;
   - `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
   - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`;
   - `cargo test -p borzoi-oracle-harness hostile::`;
   - `cargo test -p borzoi`: lib 1183 passed, `tests/all` 790 passed;
   - the whole ignored grid;
   - `bash tools/ci/corpus-sweeps.sh lsp`.

## Round 2: stopped before starting, as asked

The first review's six findings, from `refs/reviews/claude/producer-framework-is-the-builds-2032/1` on `9d7eb8f`, are read. I agree with all five that need a fix. The shape you describe is the right one: one `Build` type holding the alias, the `targets` key and the effective framework; one walk per entry that gives every project its build or "left out, because…"; and the sidecar's plan as a projection of that walk, declining when anything in the subtree is left out.

**I have not started**, because by my estimate it makes the change much larger. You asked me to stop in that case.

**What it takes:**

| Part | What | Estimate |
|---|---|---|
| The walk | A `Build` type from one constructor (the key resolved for both SDK shapes, and the long-moniker `targets` key as `lookup_target_for_tfm` resolves it, finding 3). Findings 2 and 4: the alias kept for dispatch, and a rejected project voting undecided from round one. Finding 5: paths resolved through `canonicalise_directory` of the owning project's folder before joining. Per-project outcomes with reasons. | about 250 lines in `closure.rs`, much of it replacing what is there |
| The plan | The entry walk's result handed to `plan_csharp_builds`, and each C# reference's `project_tfms` taken as the decided subtree (finding 1), declining on anything left out. The per-reference `resolve_transitive_project_tfms` call goes. | about 100 lines in `semantic.rs` |
| Finding 6 | The #2232 non-claim in the module doc, and a pinned nested `SetTargetFramework` test (C# → C#) against a real build. | about 60 lines |
| Plan-level tests | The chain test to the plan the sidecar is handed: both SDK shapes (SDK 8.0.4xx via `BORZOI_DOTNET_ROOT_SDK8`), a linked folder, a stale restore further in. A property over generated graphs: no project in any plan is built as other than the entry's one decision. | about 400 lines |

**In all**, roughly 700–900 more added lines on top of about 1,300, in the same files.

**The narrower alternative you named:** land the direct references only, with every C# subtree of ordinary frameworks kept as on `main`. That fixes the issue's case, the entry's own reference. But "kept as on `main`" means keeping `main`'s alias matching for subtrees, which the grid shows is wrong only when a platform is involved. It would need its own rule for "ordinary", which is a guard of the kind you asked me not to add, and #2032's deeper half would stay open.

**My recommendation:** the full shape, as one change. The walk's per-project result is exactly what the plan needs to be a projection, so splitting the two would mean writing the projection twice. By the project's CLAUDE.md, a structural redesign mid-review is also the trigger for an independent design review. That is your call to make or waive. I'll wait for your word.
