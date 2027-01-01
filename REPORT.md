# #1852: two referenced DLLs with one name (fourth round)

**Commit:** `83c40ea84` on `claude/first-reference-wins-1852`, on `9536cf3ad`. It replaces `af52e2420`. The claim is the same:

> If two referenced DLLs share a name and the SDK's own rules settle which one the compiler gets, use that one alone. That's the higher assembly version, then the higher file version, then the framework's. Of two copies of one file, either will do. If those rules don't settle it, everything is as on main, and the references don't count as incomplete because of it.

## Codex's four findings, all fixed

1. **Another targeting pack than the build's:** we take the highest one installed. Now a clash with the framework is only settled if we know that the build uses that one. The assets file says so if the restore downloaded the pack. If it didn't, the SDK had the pack in its own folder, so a single one there is the build's. If a file outside the SDK sets a pack's version, nothing is settled.
2. **Versions as metadata:** `AssemblyVersion`, `FileVersion` and the other names in the list below now count as a change of the rules. In a real build with such a project, the compiler reads the lowest DLL of the two.
3. **Copies with other documentation:** two copies are one only if the XML files beside them are the same too, or neither has one.
4. **The count in the long test** goes by verdicts now.

## Every input of the SDK's conflict task

From the decompiled `ResolvePackageFileConflicts`, `ConflictItem` and what they call, in SDK 10.0.401, and the targets that run them. "Unsettled if set" means by any file outside the SDK.

| Input | What we do |
|---|---|
| The references: package and framework DLLs, in any order | Modelled |
| Other `Reference` items, such as a project's own | Unsettled if there is one. `NETStandard.Library`'s own don't count, as we have them |
| A reference's `Aliases` (leaves it out) and `HintPath` (its path) | Unsettled if set |
| Its `AssemblyVersion` and `FileVersion` | Modelled: from the pack's list, or else from the DLL. Unsettled if set |
| Its `NuGetPackageId` and `NuGetPackageVersion` | Modelled, from the package's folder. Unsettled if set |
| Whether its file exists | Modelled: a DLL that we can't read settles nothing |
| `PackageOverrides`, which is the `PackageConflictOverrides` items | The frameworks' own lists: unsettled if they could decide. Otherwise unsettled if set |
| `PreferredPackages`, which is `$(PackageConflictPreferredPackages)` | Modelled: a targeting pack wins a tie. Unsettled if set |
| `TargetFrameworkDirectories`, which is `$(TargetFrameworkDirectory)` | Only .NET Framework has lists there, and we hold none of its DLLs. Unsettled if set |
| `PlatformManifests`, `ReferenceCopyLocalPaths`, `OtherRuntimeItems`, `Analyzers`, and a reference's `Private`, `TargetPath`, `DestinationSubPath` and `DestinationSubDirectory` | Nothing to do: they decide what is copied or analysed, and not which references are left |
| **Which targeting pack:** `KnownFrameworkReference`, `TargetingPackVersion`, `$(NetCoreTargetingPackRoot)`, `TargetingPack`, `ResolvedTargetingPack` | Modelled as in finding 1. Unsettled if set |
| **What runs:** the task, its assembly, the target `_HandlePackageFileConflicts` and those it needs, and the list of targets that it's on | Unsettled if set |

A target that changes one of these during the build, without naming it, stays out of scope, as for any item.

## The count again

**25 projects get other DLLs than on `main`. In the 24 that have a build, each of the 100 DLLs that changed is what the build passes to `fsc`.** The 25th is Grpc.AspNetCore 2.85.0, which refuses F# projects.

| Projects | With a clash | Other DLLs than `main` | Of those, all as `fsc` gets them | Whole list as `fsc`'s: `main` → now |
|---|---|---|---|---|
| our own corpus | 2 of 6 | 0 | | 6 → 6 |
| one package each: net10.0 with ASP.NET Core | 8 of 167 | 1 | 1 | 162 → 163 |
| net8.0 | 70 of 167 | 10 | 10 | 141 → 148 |
| net8.0 with ASP.NET Core | 74 of 167 | 13 | 12, and one has no build | 145 → 157 |
| netstandard2.0 | 30 of 166 | 1 | 1 | 122 → 123 |
| **all** | 184 of 673 | 25 | 24 | 576 → 597 |

- **Three fewer than last time, all from finding 3.** They're the three projects on `WoofWare.Myriad.Plugins` 2.3.2. That package comes with a copy of another package's DLL, and only the other has an XML file beside it. The three on 11.0.16 are still among the 25, but keep both DLLs of five such pairs. Findings 1 and 2 cost nothing here.
- **Your call:** of two copies where just one has an XML file, we could use that one. Its documentation is right for both, as they're the same DLL. That would bring all of these back. I kept to your rule.
- **How I compared:** I had MSBuild run each project's build up to `fsc` without running it, and took the `-r:` arguments. 609 projects have such a list. The other 64 don't restore, or refuse F#.
- **Nothing got worse:** no list that was right on `main` is wrong now, and no project's references changed between complete and incomplete.
- **12 lists still differ from `fsc`'s**, and did on `main`. 9 get ASP.NET Core from a package, which we can't see (below). The other 3 are System.Reactive 4.2.0, where we lack one DLL.
- **The restore differs a little:** I had to restore the packages again. Three netstandard2.0 projects had been restored without `NETStandard.Library` last time, and have it now. They have no clash.

## What settles a clash

- **Who takes part:** DLLs of packages and of the framework, with the same file name, assembly name and key. `settled` in `crates/lsp/src/reference_choice.rs` has the rule, taken from the SDK's task.
- **"The framework's" means a targeting pack's.** In older frameworks, which are packages themselves (`NETStandard.Library` 2.0), the SDK doesn't prefer the framework in a tie. So we leave that tie as on `main`.
- **A targeting pack's versions come from its own list** (`FrameworkList.xml`), as the SDK reads them there and not from the DLL.
- **What doesn't count as settled,** and so is as on `main`: a project's output is one of the DLLs; a file version can't be read where it would decide; the framework's list of packages that it replaces could decide otherwise; a loser that ties with such a package, as the SDK can then leave it in; or a file outside the SDK sets one of the inputs above.
- **`sorted_as_msbuild_does` and `load_ranks`** are gone, and nothing depends on #2480.

## Wrong on `main`, and still wrong

`reference_choice_msbuild_diff` pins these as "not settled, and WRONG (#1530)". None of them gives a wrong DLL in the 609 projects that have a build. They could go into one issue:

- The framework replaces a package whose DLL has a higher version (`System.Memory` 4.9.9, in a made-up package): we use the package's, and the build uses the framework's.
- Two packages' DLLs tie in everything, or a package's ties with `NETStandard.Library`'s: we use both, and the compiler reads one.
- Keys or file names differ.
- A package's DLL beside a project's output of the same version: we use both.
- The project changes the SDK's rule.

**Worth its own issue, as last time: a framework that comes with a package is invisible.** With only Giraffe or Serilog.AspNetCore 6.0.1, a net8.0 project gets all of ASP.NET Core; we lack its 138 DLLs, and say that the references are complete. The assets file says so, in `frameworkReferences` on the package's entry, and `enumerate_target` in `project_assets/enumerate.rs` doesn't read that.

## How I know

- **`reference_choice_msbuild_diff`:** 56 real builds. Outside the clashes that aren't settled, we hold exactly what the compiler reads and what the build gives it. In those that aren't, we hold exactly the highest versions, as on `main`. It pins which are settled.
- **A random test** runs the SDK task's algorithm, written out from its decompiled code, over every order of the DLLs and everything that we don't know of the build. Nothing but our choice, or a copy of it, may reach the compiler. 400,000 cases pass.
- **`alias_resolve_through_diff`:** 122 lines moved, all where two of the DLLs are copies of one file. 200 answers went from none to agreeing with F#, and 4 to something that the test doesn't grade. None got worse.
- **The other tests that I'd changed for "incomplete" are back to `main`'s.** That includes `same_name_unification_diff`, so its check that no other `fsc` error slips by isn't in this commit. It's in `0680ba610`, if you want it on its own.
- **Undo checks:** 22 parts of the last round and 8 of this one, one at a time, and a test failed each time.

## What a subagent found, in the last round

It called the SDK's real task on 420,000 random sets of DLLs, built 15 projects with real packages, and made projects of its own. **No project with real packages got a wrong DLL,** but it found three made-up ones where we took a clash for settled and it wasn't. In the first two we'd have used only the wrong DLL, where `main` also keeps the right one. All are fixed, and we now do the right thing in each, or the same as `main`:

- **netstandard2.0:** a package's DLL ties with `NETStandard.Library`'s. We took the framework's, and the build takes the package's.
- **`Accessibility.dll`** in the WindowsDesktop pack says file version 4.0.0.0 of itself, and the pack's list says 10.0. It's the only such DLL in the 66 packs that it compared.
- **netcoreapp2.1:** two packages tie, the framework replaces one, and a third beats both. The SDK then leaves in the one that it didn't replace.

A fourth, a project that sets `PackageConflictPreferredPackages` itself, went away with the first. **Nobody but me has tried to break these fixes.**

## Checks

| Check | Result |
|---|---|
| Format, workspace clippy, featureless clippy for `borzoi-assembly`, strict docs for both crates | Pass, on this commit |
| The comparisons with real builds, `fsc`, FCS and Roslyn (`reference_choice`, `same_name`, `alias`, `reference_set`, `xml_doc_inheritdoc_diff`), and the unit tests of the code that changed | 81 integration and 506 unit tests pass, on this commit |
| The table of hostile inputs | Pass, on this commit |
| All of `borzoi`'s unit tests | 1304 pass, just before the last rebase |

**Left to CI:** the rest of `borzoi`'s integration tests, the other crates' suites, the sweeps and the whole-project gate. None of the gate's six projects gets other DLLs, so I don't expect its manifest to move.

**Not checked:** macOS and Windows; several package folders.

## #1028

Unchanged. Its report says where it stands. I'm stopping here until 6 January.
