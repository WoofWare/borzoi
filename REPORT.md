# #2278, points 2 and 3: a reference that asks for another build

- **Branch:** `claude/reference-asks-for-a-build-2278`, one commit, `5f1861413`, on `origin/main` `7ffdad020`.
- **Status:** pushed, ready for Codex's second round.
- This covers Codex's first round too. The report on point 1 is an earlier commit of this branch.

## Codex's first round

All four findings were right. Each is fixed the simple way.

1. **A reference that we drop.** If it has metadata that isn't known to be harmless, or its `Include` holds `$(…)`, `@(…)` or `%(…)`, we leave out all the project's references. An `Include` of plain text with harmless metadata costs nothing more than before.
2. **`RestoreReadsIt` is gone.** If the project writes `AssetTargetFallback`, `TargetFrameworkMoniker` or `TargetPlatformMoniker` anywhere, we decline. **`TargetFramework` can't go that way, as every project sets it.** It doesn't need to: I had restore read `net9.0` and the build `net10.0`, and the build stops with NETSDK1005. A test holds that rule to this one property.
3. **What fills the lists is followed too.** `ResolvePackageAssets` fills `_TransitiveProjectReferences`, so its target, its task, 22 more properties and 10 more targets are now on the lists, and `SkipResolvePackageAssets` declines. The test fails if any of them is missing. 19 of the 22 decide only what comes from packages, so any value is allowed; the reason stands beside each.
4. **A target that adds the first reference.** The same verdict now marks the list incomplete, even if it's empty.

**The paragraph you asked for** is at the top of `reference_build.rs`: what an ordinary project is, and what we don't claim. In short: an ordinary project leaves how its references are built to the SDK. A project that goes out of its way to steer it can still get a wrong answer in the listed cases. One is new: a project that tells restore one thing and the build another by reading `MSBuildIsRestoring`, other than through a listed property.

5. **Found by a second subagent, after these four.** Two more wrong answers that we now decline:
   - One project referenced twice, with different `ExcludeAssets` or `IncludeAssets`. Restore goes by the first reference; we took the more permissive one. If the first has neither list, both agree and nothing changes. A test from #1181 (`an_entry_intersection_compares_each_target_by_its_strongest_edge`) expected the wrong answer for the other order, and I changed that case.
   - `TargetPlatformIdentifier` in the project. The SDK makes the platform moniker from it, and the moniker decides which build of a library is picked. The five properties that the monikers are made from are now on the list, and the test works them out too.

**Cost of this round:** none in what I could scan (the 73 build files of the devshell's packages, and this repository). I had no checkout of the F# compiler's repository this time; earlier I'd counted two project files there that set `AssetTargetFallback`. Those two now decline.

## What was wrong

App says something that makes MSBuild compile it against another build of Lib than the ordinary one. We read Lib's ordinary build and called the answer complete.

The issue named two references to one project, `ReferringTargetFrameworkForProjectReferences` and `NuGetTargetMoniker`. Real builds showed more of the same kind, all certain and wrong on `main`:

| App | The build has | `main` read |
|---|---|---|
| `ReferringTargetFrameworkForProjectReferences` or `NuGetTargetMoniker` = `.NETCoreApp,Version=v8.0` | Lib for net8.0 | net10.0 |
| `EnableDynamicPlatformResolution` with `Platform` x64 | Lib's x64 build | the AnyCPU one |
| `CurrentSolutionConfigurationContents` written in the project | Lib's Release build | Debug |
| `_GlobalPropertiesToRemoveFromProjectReferences` = `TargetFramework` | no Lib | Lib |
| `VisualStudioVersion` = `10.0`, `BuildProjectReferences` = `false` | no Lib | Lib |
| `PrepareProjectReferencesDependsOn` shortened, or one of the SDK's targets replaced | no Lib | Lib |
| a target that sets one of the properties, changes the `ProjectReference` items, or changes the SDK's own items | another build | the ordinary one |
| a default or an item of one of the SDK's own item types, such as `_TransitiveProjectReferences`, anywhere in the project | another build | the ordinary one |
| `ResolveableAssembly="false"` on the reference | no Lib | Lib |
| Lib twice, once with `SetConfiguration` or `AdditionalProperties`, in either spelling | the second one's build | the ordinary one |
| Lib for Release here, and plain through Mid | Lib's Release build | Debug |

## What we do now

- **A project that affects all its references:** we leave them all out, mark the list as incomplete, and name the setting in the message.
- **A reference with metadata that we don't know:** we leave out that project everywhere, whichever other reference or project leads to it. If Mid is the one that asks, Lib stays, because MSBuild then builds Lib for App in the ordinary way.
- **Unknown metadata** now counts as asking for another build. Before, we had a list of the names that matter, and `ResolveableAssembly` wasn't on it. Now we have a list of 32 harmless names, and a real build checks each of them. Item definitions already worked this way, and use the same list.

## How we know that the list is complete

- **Properties, targets, items and tasks.** `reference_build_register` has each of the six SDKs in the devshell write out a project with all its imports (`-preprocess`). From that it works out which targets lead to `ResolveProjectReferences`, which items carry references through them, and every property they read. The lists in `crates/msbuild/src/reference_build.rs` must be exactly that: 77 properties, 23 targets, 16 item types, 10 tasks. A task sees a property only if a target passes it, so nothing else gets in.
- **Metadata.** Only a task's own code says which metadata it reads, so no list of the bad names could be complete. That's why this one lists the harmless names.

## What it doesn't claim

- What the referenced project says about itself.
- Properties from the command line, and building through a solution.
- A target that writes a property under a computed name. Some packages do that, and declining would lose the references of every project that uses them. `DisableTransitiveProjectReferences` already makes the same trade.
- C# projects.
- What happens to the DLLs once the references are built, and two projects with one assembly name.
- **One project spelt two ways through a symbolic link** (`../Lib` and `../links/L`), one of them for Release. We take them for two projects, as the graph does everywhere. The subagent showed that this is wrong today.

## Cost

- **The F# compiler's repository and the Myriad corpus** (217 project files, 194 references), before Codex's round: no project tripped a rule. `ShouldUnsetParentConfigurationAndPlatform` is set to `false` in one, which is allowed. Every metadata name on a reference there is on the harmless list or was declined already.
- **358 NuGet packages in the devshell** (63 build files): none names any of these.
- **Custom metadata** on a reference, which MSBuild ignores, now loses that reference. None of the above has any.

## How the tests show it

- **`fsharp_references_asking_for_another_build_match_msbuild`:** 28 projects, each really built with SDK 10.0.401, with Lib's ordinary build on disk to be picked by mistake. In each the build has something else, and we leave Lib out and say so. The plain project beside them is exact. With the change undone, all 16 of the rows I had by then failed; four came from the subagent and eight from Codex's round and the second subagent.
- **`fsharp_harmless_metadata_and_properties_match_msbuild`:** every harmless metadata name with two values, and 30 harmless properties at once. Our references are the build's, and exact.
- **Mutations:** 17, and 15 more since, each caught.

## What the subagent found

It tried 110 projects and found 22 wrong ones, all wrong on `main` too. Fixed: defaults and items of the SDK's own types, `_TransitiveProjectReferences`, and names written with `%XX` escapes. It also found harmless names that I'd missed (`Watch`, `Publish` and others), now on the list. I ran 14 of its cases again, and all decline.

Not fixed, and listed above or below: the symbolic link, an item type under a computed name, and a DLL that arrives by a `Reference` with a `HintPath`.

**The second subagent**, on this round's changes: 122 projects, 21 wrong. I ran them all again on the final rules. 13 now decline, and 8 are still wrong. The 8 are all on the "doesn't claim" list:
- a target that takes a DLL off `ReferencePath` once the references are built (3);
- two projects with one assembly name, of which the compiler gets one (3);
- restore and the build told apart by `ExcludeRestorePackageImports` (1);
- the duplicate reference inside Mid rather than App (1).

Four that were exact now decline: a platform or framework version set by hand (3), and Lib referenced twice with `ExcludeAssets` first (1).

Needless declines that it noted and I left: `Include="@(LocalRef)"` in a reference that we can't read, `SetTargetFramework` naming the ordinary framework, metadata of the project's own.

## A known gap that this closes

`a_restore_time_target_rewriting_a_reference_is_a_pinned_gap` pinned a wrong answer from #2138: a target that changes the project's references before restore. We now decline there, so I renamed the test and turned it around. The same target in Lib would still mislead us about App.

`generic_item_verdicts.txt` moves by five lines, from "not exact" to "exact, 0 rows": lists of references with a harmless default (`Pack`) and no items in them.

## Checks

**On this commit:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy, all 1,265 unit tests of `borzoi`, and the 35 tests of `reference_set_msbuild_diff`, most of them real builds. All passed.

**On `fa46f3245`,** which differs only in the rule about duplicate references: all 1,688 unit tests of `borzoi-msbuild`, and 195 integration tests of both crates that concern references, definitions and item lists. All passed. One unit test of `borzoi` failed there (the one from #1181), and led to the last change.

**On an earlier version, before Codex's round:** every test of both crates and their corpus sweeps, all passed after two expected updates.

**A mistake on the way:** for a short while the branch held a rule that declined in nearly every SDK project, because the SDK's own WebAssembly manifest writes `TargetPlatformVersion`. I'd pushed it before running the real builds, which would have caught it. That version is gone.

**Left to CI:** the full integration suites, strict docs, the corpus sweeps, `project-corpus-gate.sh` (it clones repositories that this session can't reach), and the ignored `edge_grid_matches_msbuild`. No project that targets several frameworks was tested with real builds.

**`generic_item_verdicts.txt`:** the second half of #2465 moves lines of the same file. Whichever is merged second has to regenerate it.

## Follow-ups

- **A wrong answer about packages, on `main` too.** With `SkipResolvePackageAssets=true` the build references no package, and we still list them all (`FSharp.Core`, say). This branch leaves out the project's references there, but not its packages. The row for it in the real-build table pins this.

- `<Reference Include="Lib"><HintPath>` to another build of Lib, beside a project reference to it: the build takes the hinted DLL, and we take Lib's ordinary one. Wrong on `main` too.
- One project spelt directly and through a symbolic link.
- #2160 can build on this: a graph edge can now say "leave this project out, however it's reached" (`EdgeKind::OtherBuild`).
