# #1852: two referenced DLLs with one name (fifth round)

**Commit:** `a8a61a0f0` on `claude/first-reference-wins-1852`, on `2142bee41`. It replaces `83c40ea84`. The claim is the same:

> If two referenced DLLs share a name and the SDK's own rules settle which one the compiler gets, use that one alone. That's the higher assembly version, then the higher file version, then the framework's. Of two copies of one file, either will do. If those rules don't settle it, everything is as on main, and the references don't count as incomplete because of it.

## Codex's three findings, all fixed

1. **A target that changes the references first.** I counted the closed check, "nothing is settled if anything outside the SDK runs build code": **it leaves 11 of the 25 projects** that get other DLLs, so I didn't take it. Everyday packages are the reason. `System.Text.Json`, `Microsoft.Extensions.Options` and `Microsoft.Extensions.Logging.Abstractions` bring targets that sort out their analyzers. Instead, the list now has every item and target that the SDK uses from `ResolvePackageAssets` to the conflict task, 30 targets and 98 items. **With it, all 25 are left.**
2. **An alias that only the assets file has:** we read `aliases` from there, for each DLL. One that has an alias settles nothing.
3. **A targeting pack restored as a package:** its version is known only if the assets file names it, as a download or as a package, or if it names none and one is installed.

**Not claimed:** a target that changes the references in another way than by these names.

**How the list stays closed:** a test reads the SDK's own target files, follows them from the three targets that make the references and settle the clashes, and fails on any item or target that isn't in our lists. 13 of the 98 items don't count, as every other project or package defines them: `PackageReference`, `FrameworkReference` and `PackageDownload`, whose effect is in the assets file, and those about analyzers, warnings and what is copied to the output.

## Every input of the SDK's conflict task

From the decompiled `ResolvePackageFileConflicts`, `ConflictItem` and what they call, in SDK 10.0.401, and the targets that run them. "Unsettled if set" means by any file outside the SDK.

| Input | What we do |
|---|---|
| The references: package and framework DLLs, in any order | Modelled |
| `ResolvedCompileFileDefinitions` and the other items on the way from the assets file to the task | Unsettled if set |
| Other `Reference` items, such as a project's own | Unsettled if there is one. `NETStandard.Library`'s own don't count, as we have them |
| A reference's `Aliases` (leaves it out) | Modelled: read from the assets file, and then it settles nothing. Unsettled if set |
| Its `HintPath` (its path) | Unsettled if set |
| Its `AssemblyVersion` and `FileVersion` | Modelled: from the pack's list, or else from the DLL. Unsettled if set |
| Its `NuGetPackageId` and `NuGetPackageVersion` | Modelled, from the package's folder. Unsettled if set |
| Whether its file exists | Modelled: a DLL that we can't read settles nothing |
| `PackageOverrides`, which is the `PackageConflictOverrides` items | The frameworks' own lists: unsettled if they could decide. Otherwise unsettled if set |
| `PreferredPackages`, which is `$(PackageConflictPreferredPackages)` | Modelled: a targeting pack wins a tie. Unsettled if set |
| `TargetFrameworkDirectories`, which is `$(TargetFrameworkDirectory)` | Only .NET Framework has lists there, and we hold none of its DLLs. Unsettled if set |
| `PlatformManifests`, `ReferenceCopyLocalPaths`, `OtherRuntimeItems`, `Analyzers`, and a reference's `Private`, `TargetPath`, `DestinationSubPath` and `DestinationSubDirectory` | Nothing to do: they decide what is copied or analysed, and not which references are left |
| **Which targeting pack:** `KnownFrameworkReference`, `TargetingPackVersion`, `$(NetCoreTargetingPackRoot)`, `TargetingPack`, `ResolvedTargetingPack` | Modelled as in finding 3. Unsettled if set |
| **What runs:** the task, its assembly, all 30 targets, and the list that they're on | Unsettled if set |

## The count again

**25 projects get other DLLs than on `main`. In the 24 that have a build, each of the 100 DLLs that changed is what the build passes to `fsc`.** The 25th is Grpc.AspNetCore 2.85.0, which refuses F# projects.

| Projects | With a clash | Other DLLs than `main` | Of those, all as `fsc` gets them | Whole list as `fsc`'s: `main` → now |
|---|---|---|---|---|
| our own corpus | 2 of 6 | 0 | | 6 → 6 |
| one package each: net10.0 with ASP.NET Core | 8 of 167 | 1 | 1 | 162 → 163 |
| net8.0 | 70 of 167 | 10 | 10 | 141 → 148 |
| net8.0 with ASP.NET Core | 74 of 167 | 13 | 12, and one has no build | 145 → 157 |
| netstandard2.0 | 31 of 166 | 1 | 1 | 122 → 123 |
| **all** | 185 of 673 | 25 | 24 | 576 → 597 |

- **Three fewer than in the third round, all because of copies with other documentation.** They're the three projects on `WoofWare.Myriad.Plugins` 2.3.2. That package comes with a copy of another package's DLL, and only the other has an XML file beside it. The three on 11.0.16 are still among the 25, but keep both DLLs of five such pairs. Findings 1 and 2 cost nothing here.
- **Your call:** of two copies where just one has an XML file, we could use that one. Its documentation is right for both, as they're the same DLL. That would bring all of these back. I kept to your rule.
- **How I compared:** I had MSBuild run each project's build up to `fsc` without running it, and took the `-r:` arguments. 609 projects have such a list. The other 64 don't restore, or refuse F#.
- **Nothing got worse:** no list that was right on `main` is wrong now, and no project's references changed between complete and incomplete.
- **12 lists still differ from `fsc`'s**, and did on `main`. 9 get ASP.NET Core from a package, which we can't see (below). The other 3 are System.Reactive 4.2.0, where we lack one DLL.
- **The restore differs a little each time:** two other netstandard2.0 projects now have `NETStandard.Library`, which they'd been restored without before. Our list for each is the same as `fsc`'s. All other projects have the same packages as in the last round, and we choose the same DLLs.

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

- **`reference_choice_msbuild_diff`:** 57 real builds. Outside the clashes that aren't settled, we hold exactly what the compiler reads and what the build gives it. In those that aren't, we hold exactly the highest versions, as on `main`. It pins which are settled.
- **A random test** runs the SDK task's algorithm, written out from its decompiled code, over every order of the DLLs and everything that we don't know of the build. Nothing but our choice, or a copy of it, may reach the compiler. 400,000 cases pass.
- **`alias_resolve_through_diff`:** 122 lines moved, all where two of the DLLs are copies of one file. 200 answers went from none to agreeing with F#, and 4 to something that the test doesn't grade. None got worse.
- **The other tests that I'd changed for "incomplete" are back to `main`'s.** That includes `same_name_unification_diff`, so its check that no other `fsc` error slips by isn't in this commit. It's in `0680ba610`, if you want it on its own.
- **Undo checks:** 22 parts of the third round, 8 of the fourth and 5 of this one, one at a time, and a test failed each time.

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
| The comparisons with real builds, `fsc`, FCS and Roslyn (`reference_choice`, `same_name`, `alias`, `reference_set`, `xml_doc_inheritdoc_diff`), and the unit tests of the code that changed | 81 integration and 507 unit tests pass, on this commit but for one comment |
| The table of hostile inputs | Pass, on this commit |
| All of `borzoi`'s unit tests | 1304 passed in the last round. This time I ran only those of the code that changed |

**Left to CI:** the rest of `borzoi`'s integration tests, the other crates' suites, the sweeps and the whole-project gate. None of the gate's six projects gets other DLLs, so I don't expect its manifest to move.

**Not checked:** macOS and Windows; several package folders.

## #1028

Unchanged. Its report says where it stands. I'm stopping here until 6 January.
