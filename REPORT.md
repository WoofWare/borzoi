# #2278, points 2 and 3: a reference that asks for another build

- **Branch:** `claude/reference-asks-for-a-build-2278`, one commit, `81dd6d4`, on `origin/main` `39acbb9`.
- **Status:** gated and pushed. Ready for Codex.
- This replaces the report on point 1, which is the parent commit of this one.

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

- **Properties, targets, items and tasks.** `reference_build_register` has each of the six SDKs in the devshell write out a project with all its imports (`-preprocess`). From that it works out which targets lead to `ResolveProjectReferences`, which items carry references through them, and every property they read. The lists in `crates/msbuild/src/reference_build.rs` must be exactly that: 51 properties, 12 targets, 16 item types, 9 tasks. A task sees a property only if a target passes it, so nothing else gets in.
- **Metadata.** Only a task's own code says which metadata it reads, so no list of the bad names could be complete. That's why this one lists the harmless names.

## What it doesn't claim

- What the referenced project says about itself.
- Properties from the command line, and building through a solution.
- A target that writes a property under a computed name. Some packages do that, and declining would lose the references of every project that uses them. `DisableTransitiveProjectReferences` already makes the same trade.
- C# projects.
- **One project spelt two ways through a symbolic link** (`../Lib` and `../links/L`), one of them for Release. We take them for two projects, as the graph does everywhere. The subagent showed that this is wrong today.

## Cost

- **The F# compiler's repository and the Myriad corpus** (217 project files, 194 references): no project trips a rule. `ShouldUnsetParentConfigurationAndPlatform` is set to `false` in one, which is allowed. Every metadata name on a reference there is on the harmless list or was declined already.
- **358 NuGet packages in the devshell** (63 build files): none names any of these.
- **Custom metadata** on a reference, which MSBuild ignores, now loses that reference. None of the above has any.

## How the tests show it

- **`fsharp_references_asking_for_another_build_match_msbuild`:** 20 projects, each really built with SDK 10.0.401, with Lib's ordinary build on disk to be picked by mistake. In each the build has something else, and we leave Lib out and say so. The plain project beside them is exact. With the change undone, all 16 of the rows I had by then failed; the last four came from the subagent.
- **`fsharp_harmless_metadata_and_properties_match_msbuild`:** every harmless metadata name with two values, and 19 harmless properties at once. Our references are the build's, and exact.
- **Mutations:** 17, each caught.

## What the subagent found

It tried 110 projects and found 22 wrong ones, all wrong on `main` too. Fixed: defaults and items of the SDK's own types, `_TransitiveProjectReferences`, and names written with `%XX` escapes. It also found harmless names that I'd missed (`Watch`, `Publish` and others), now on the list. I ran 14 of its cases again, and all decline.

Not fixed, and listed above or below: the symbolic link, an item type under a computed name, and a DLL that arrives by a `Reference` with a `HintPath`.

## A known gap that this closes

`a_restore_time_target_rewriting_a_reference_is_a_pinned_gap` pinned a wrong answer from #2138: a target that changes the project's references before restore. We now decline there, so I renamed the test and turned it around. The same target in Lib would still mislead us about App.

`generic_item_verdicts.txt` moves by five lines, from "not exact" to "exact, 0 rows": lists of references with a harmless default (`Pack`) and no items in them.

## Checks

**On the commit before the last rebase** (`8c13851`, on `9dddaa8`), everything through `nix develop`:
- `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy and docs, and strict docs for both crates: passed.
- `borzoi-msbuild`: 1,686 unit tests passed; integration tests 463 passed, **1 failed**. `borzoi`: 1,264 unit tests passed; integration tests 824 passed, **1 failed**.
- **The two failures** were expected movement, described above: the pinned gap that's now closed, and the five manifest lines. I changed the test and the manifest, and both pass.
- `tools/ci/corpus-sweeps.sh msbuild lsp`: passed, run after those two fixes.

**On the pushed commit** (`main` moved by #2450, which touches only the parser and printer): formatting, workspace clippy, and 225 tests that concern references and definitions, real builds included. All passed. I didn't run the full suites again.

**Not run:**
- `tools/ci/project-corpus-gate.sh`. It clones repositories that this session has no access to. #2138 notes that none of its projects has a project reference, so I expect nothing to move, but I haven't seen it.
- The ignored `edge_grid_matches_msbuild` (1,200 builds). Its short version in the normal suite passed.
- Codex, as you asked.
- A project that targets several frameworks, with real builds. A unit test covers the graph's side of it.

## Follow-ups

- `<Reference Include="Lib"><HintPath>` to another build of Lib, beside a project reference to it: the build takes the hinted DLL, and we take Lib's ordinary one. Wrong on `main` too.
- One project spelt directly and through a symbolic link.
- #2160 can build on this: a graph edge can now say "leave this project out, however it's reached" (`EdgeKind::OtherBuild`).
