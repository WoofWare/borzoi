# #2138: what `project.assets.json` can say about project references

An investigation only, with no product change. Main at `5a99959`, SDK 10.0.401 (the devshell's), on Linux.

## Summary

- On a fresh restore, the entry's `project.assets.json` matched the real build in all 1,208 cells of #1189's grid. Every project the build reaches past an entry reference's own output was predicted correctly, and so was everything reached one reference further in. What the file can't give is whether an entry reference's own output reaches `ReferencePath`. The build decides that from the reference's metadata alone, by a rule restore plays no part in, and it fits all 604 entry cells.
- In the grid, main declines 688 of the 1,208 cells. Reading what flows past the output from the file, and the output from the build's own reading, answers all 688 exactly, with no wrong answer.
- In 357 of those 688 cells main folds less than the build; in the other 331 it already folds what the build does, but can't say so.
- The pinned gap `a_restore_time_target_rewriting_a_reference_is_a_pinned_gap` (exact and wrong on main) is also settled by the file.
- The real projects we test on can't measure any of this: none of the six projects in the whole-project corpus has a project reference (`project-refs=0` on each line of `crates/corpus-diff/manifests/project_corpus.txt`).
- What the file can't give:
  - whether an entry reference's own output is referenced (the build's own reading answers it);
  - `DisableTransitiveProjectReferences`;
  - targets that rewrite references at build time;
  - whether the file is fresh.

  A missing file gives nothing, but the LSP's own entry-only offline restore writes the same entries. A stale file gives wrong answers that look certain. Main checks only that the file exists, so its package answers already rest on that assumption.

## Where the build reads a project reference from

Read from SDK 10.0.401 and confirmed by the data below:

- **The entry's own references** reach `ResolveProjectReferences` as the entry's evaluation has them. Whether the output lands on `ReferencePath` is decided by the build's reading of the reference's metadata: `ReferenceOutputAssembly`, `OutputItemType` and `BuildReference`. Restore plays no part in it.
- **Everything further in** is added by `IncludeTransitiveProjectReferences`, unless `'$(DisableTransitiveProjectReferences)' == 'true'`. It adds `@(_TransitiveProjectReferences)`, which `ResolvePackageAssets` computes from the entry's assets file (`Microsoft.PackageDependencyResolution.targets`, lines 489–494). These items carry none of the original metadata, so each one's output is referenced.

So the assets file is where the build itself takes everything past the entry's references. Reading it there means reading the build's input, not modelling restore.

### The fields

- `targets["<tfm>"]["<Name>/<version>"]` with `"type": "project"`: every project in the entry's restore graph, its `dependencies` (the projects and packages it brings, so the restore graph's edges) and its `compile` assets.
  - `bin/placeholder/<Name>.dll` means the project flows.
  - `_._` means it is in the graph but its compile assets are excluded (an `ExcludeAssets`/`IncludeAssets` that removes `compile`).
  - Absent means restore never reached it (`PrivateAssets="all"` one level down, or a reference restore read as `ReferenceOutputAssembly` false).
- `libraries["<Name>/<version>"]`: `path` and `msbuildProject`, to tie a library to a project file.
- `project.restore.frameworks["<tfm>"].projectReferences["<path>"]`: the entry's own references as restore read them, with `includeAssets`, `excludeAssets` and `privateAssets`. A reference restore read as `ReferenceOutputAssembly` false is left out altogether. For example, in `refset-fs-roa-false`, `BuildTool` (`ReferenceOutputAssembly="false"`) appears in neither `projectReferences` nor `targets`.

## The grid: method and results

I ran `reference_set_msbuild_diff::edge_grid_matches_msbuild`, the full ignored grid of #1189, on main. A temporary `eprintln!` (not committed) printed, per cell, what we fold and whether it is exact, against what the build references. The grid's 604 shapes each sit on the entry's own edge (Entry → `L` → `D`) and one step in (Transitive → Mid → `L` → `D`), so 1,208 cells. The run itself passed: 520 exact, 688 declined, as the test reports.

A script then read each fixture's `Entry/obj/project.assets.json` and `Transitive/obj/project.assets.json`, as the real build left them, and classed `L` and `D` there as compile, `_._` or absent.

| Position | What the file says | Cells | The build references |
|---|---|---|---|
| Entry | `L` and `D` absent | 300 | `D`: never (`L`: 126 yes, 174 no) |
| Entry | `L` and `D` `_._` | 120 | `D`: never (`L`: 88 yes, 32 no) |
| Entry | `L` and `D` compile | 184 | `D`: always (`L`: 114 yes, 70 no) |
| One step in | absent | 330 | neither |
| One step in | `_._` | 150 | neither |
| One step in | compile | 124 | both |

So:

- **Past the output, on the entry's edge:** the build references `D` exactly when the file gives `D` compile assets (604 of 604).
- **One step in:** the build references `L`, and `D`, exactly when the file gives each one compile assets (604 of 604).
- **The entry's own output** (`L` on the entry's edge): every class of the file holds both outcomes, so the file can't tell. Grouping the 604 cells by `ReferenceOutputAssembly`, `OutputItemType`, `BuildReference` and the target's language gives 122 groups, none ambiguous. One rule fits them all: the output is referenced exactly when `BuildReference` is not `false` and either
  - `ReferenceOutputAssembly` reads true as MSBuild reads a boolean (absent, `true` and `on` do; `" true "`, `%2574rue` and `false` don't), or
  - `OutputItemType` is `Reference`.

  The language and the asset filters don't enter. The fit comes from the same cells it is checked on, so it is a fitted rule, not an independent check. Main's 248 exact entry cells all agree with it.

What reading the file would do to main's 688 declines:

| Position | Main exact | Main declines, folding what the build does | Main declines, folding less | Assets reading right |
|---|---|---|---|---|
| Entry | 248 | 103 | 253 | 604 / 604 (past the output; the output by the rule above) |
| One step in | 272 | 228 | 104 | 604 / 604 (both) |

The F# and C# targets are split evenly among the declines: 166 and 190 on the entry's edge, 166 and 166 one step in. For a C# target, main lets the sidecar's node stand for its whole subtree. The file instead says which projects past it flow, which is the build's answer.

### #1189's settings, one by one

| Setting in the grid | Settled by the file? |
|---|---|
| `ReferenceOutputAssembly` vocabulary (`on`, `" true "`, `%2574rue`, `false`, `true`, absent) | What flows past the output: yes, because the file records restore's reading, whatever it was. The output itself: no, but restore has no part in it, and the build's reading above decides it. |
| `IncludeAssets`, `ExcludeAssets`, `PrivateAssets`: plain, the empty list `;`, an escape restore decodes again (`co%256dpile`), and combinations | Yes. The file holds the result after NuGet's own decoding (`_._` or absent). |
| `OutputItemType` (`Reference`, `Content`, `None`, `EmbeddedResource`) | It affects only the output (the rule above). What flows past it is the file's. |
| `BuildReference="false"` | It affects only the output. Caveat: in the grid nothing else builds `L`. I did not test a solution where another reference builds it. |
| F# or C# target | Yes, for what flows past it, both kinds alike. |
| `ReferenceOutputAssembly="on"` written only where restore doesn't evaluate it (`ExcludeRestorePackageImports`, `MSBuildIsRestoring`) | Yes, for what flows past the output: the file records what restore saw. |
| One step in (Transitive → Mid → `L` → `D`) | Yes, both bits: the entry's file lists the whole closure. |
| A restore-time target (`BeforeTargets="_GenerateProjectRestoreGraphPerFramework"`) setting `ReferenceOutputAssembly=false`, the pinned gap | Yes. App's file lists neither Lib nor Deep, so Deep doesn't flow. The output Lib reaches by the build's reading (`ReferenceOutputAssembly` absent, so true). The build: Lib, not Deep. |
| `DisableTransitiveProjectReferences` (the transitive-policy tests) | **No.** Restore doesn't apply it: in `refset-transitive-disabled-fs`, App's file still lists Deep with compile assets while the build references only Lib. It stays our evaluation's (`under_transitive_policy`). |

## What the file can't tell

1. **Whether an entry reference's own output is referenced.** That is the build's reading of the metadata (above), which our evaluation already makes. The answer is only as exact as the evaluated metadata, by the usual trust rules (`msbuild-trust-audit`'s checklist).
2. **`DisableTransitiveProjectReferences`**, or anything else the build gives `ResolvePackageAssets` or `IncludeTransitiveProjectReferences` and restore doesn't record. I found no other such input for project references in those two targets, but I didn't read the `ResolvePackageAssets` task's source.
3. **Build-time targets** that change `@(ProjectReference)` after restore and before `ResolveProjectReferences`. Neither the file nor our evaluation sees them, and main is equally blind to them today.
4. **A RID-specific target** (`"<tfm>/<rid>"`), multi-targeting aliases, and a TFM the build selects but restore keyed differently. The grid is single-TFM with no RID, and I didn't test these.
5. **Freshness.** See below.

## A missing file

There is nothing to read. Today that is already a decline for the whole env (`ReferencesDeclined::NotRestored`), and `RestoreStale` warns. Where the host opts into on-demand restore, the LSP restores entry-only into scratch (`restore.rs`: `RestoreRecursive=false`, a redirected `MSBuildProjectExtensionsPath`, offline sources). I ran a restore with that command's entry-only and scratch-output flags on App → Lib → Deep, though not its offline-source and package-folder pins: its scratch file holds the same `targets` entries for Lib and Deep, with the same compile assets, as a full restore's. So the on-demand path would get the same data, at no extra cost.

## A stale file

I restored and built App → Lib → Deep, then added Lib → Deep2.

- App's file still lists only Lib and Deep. `dotnet msbuild -t:ResolveReferences -p:BuildProjectReferences=false` against it lists Lib and Deep: the stale file's answer.
- `dotnet msbuild -restore -t:Build` references Lib, Deep and Deep2. The build a user runs restores first, so trusting the stale file would answer certainly and wrongly.
- `dotnet msbuild -t:Build` with no restore exited 1. I didn't establish why.

Main checks only that the file exists (`fsproj_diagnostics.rs`, `assets_present`), not that it is current, so its package answers already rest on a fresh file. Reading project flow from it would extend that assumption, not introduce it.

Two checks that don't compare against a new restore. Neither proves freshness:

- **Structure.** Each project library in `targets` lists its own project dependencies, so the file holds restore's graph. Where our evaluation is certain restore records an edge (a plain reference), an edge one side has and the other lacks can't be the build's. Lib → Deep2 is caught this way. It can't see an edit that changes only what restore reads differently from the build, such as a new restore-only condition, because neither side shows it.
- **Timestamps.** The file is older than some file our evaluation of a project in the closure read. Our evaluation already records its reads (`DatedReads`), and the Vfs already applies git's 2-second racy window. This catches any edit to a project file, an import or a `Directory.Build.*`, and declines on a fresh checkout, which is the safe direction. It can't see a change of environment variable, of global property or of SDK, or a file only restore reads.

## How this bears on the issue's four options

- **Option 1 (check against the file, keep only what it confirms)** only removes answers. On the grid it would turn none of the 688 declines exact. It would remove the one exact-and-wrong answer I know of on main, the pinned restore-time target.
- **Reading what flows from the file** (part of option 2): the direct edges, and each direct output's reference, still come from our evaluation (E1 stands for them). What flows past each direct reference, and everything one step in, comes from the file, which is the build's own input there. On the grid this answers all 688 declines, with no wrong answer. It rests on the file being fresh, which nothing above proves.

## What was not checked

- The full grid ran once, on Linux. I didn't check macOS.
- No real multi-project repository: the corpus has none.
- Multi-TFM, RID-specific targets, and `BuildReference=false` where another reference builds the project.
- The `ResolvePackageAssets` task's source (only its targets file).
- The cause of the no-restore build's exit 1.

## Commands

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. On a local scratch branch at `5a99959`, with a temporary per-cell `eprintln!` in `run_edge_grid`:
   `cargo test -p borzoi --test all reference_set_msbuild_diff::edge_grid_matches_msbuild -- --ignored --nocapture --exact`
   - Passed: "1208 cells graded, 520 exact, 688 declined, of which the edge followed was already the build's in 331" (262 s).
   - The edit was then reverted and the branch deleted; nothing was pushed.
2. A Python reading of each fixture's `Entry` and `Transitive` assets files, joined with the printed cells: the tables above.
3. Assets of the existing fixtures `refset-fs-private-assets`, `refset-fs-roa-false`, `refset-restore-time-target` and `refset-transitive-disabled-fs` (left in `target/tmp` by earlier runs).
4. A hand-made App → Lib → Deep (and Deep2) under the scratchpad:
   - `dotnet msbuild -restore -t:Build -getItem:ReferencePath`;
   - `dotnet restore` with the on-demand flags (`MSBuildProjectExtensionsPath`, `RestoreOutputPath` into scratch, `RestoreRecursive=false`, `NuGetAudit=false`, `NuGetInteractive=false`, `RestorePackagesWithLockFile=false`);
   - the Deep2 edit, then `-t:Build` with no restore (exit 1), `-t:ResolveReferences -p:BuildProjectReferences=false` (Lib and Deep), and `-restore -t:Build` (Lib, Deep and Deep2).
