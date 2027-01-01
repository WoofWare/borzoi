# `hint-path`: a project with a `<Reference>` is one whose references we don't know

**Commit:** `39125be3b` on `claude/reference-items-with-hint-paths`, on top of `780c3559c`. It replaces what Codex saw in round 3.

## What it claims

If we don't mark a project's references incomplete, then its `<Reference>` items add, replace and drop nothing that we don't know of. (The whole list can still be wrong for older reasons, which are at the end.) We mark them incomplete if:

- **the project has a `<Reference>` item,** except for the two packages below;
- **something outside the SDK has a say in what a build makes the references from:** one of 38 properties, such as `AssemblySearchPaths`; one of 29 item types, such as `ReferencePath`; a target in the place of one of the SDK's 31 that write those; or a target that changes the project or framework references.

Two packages' build files do the last of these and are let through, since they don't touch the compiler's references: the SDK's own trimmer, and Avalonia's unless the project asks for its private APIs.

## Round 3's findings

| Finding | Now |
|---|---|
| 1. Another `NUnit3.TestAdapter.dll` as `Content` or `None` | No answer if anything outside the SDK writes a `Content` or `None` item that may be an assembly of that name, by what its `Include` says. Nor if anything sets an `OutputItemType`, or turns on `EnableDefaultNoneItems` |
| 2. `netstandard.dll` alone passes for the whole set | The items must be exactly the package's DLLs, each once |
| 3. The package known by the name of a folder | By the folder that the assets file gives for it |
| 4. A target adds a `<ProjectReference>` | No answer. The same goes for the 11 item types that the SDK takes projects through on their way to a reference |

**One thing is different from what you asked.** You wanted every `Reference` item of both exceptions to come from the package's own file. I ask that only of NUnit's item. We know which *files* hold such an item, and not which item came from where. So the rule would have cost every `netstandard2.0` library its answer if it also has a `<Reference>` under a condition for .NET Framework, which doesn't hold. It isn't needed there: the package writes all its items or none, so if the list is exactly its DLLs, nobody has added one.

I also closed a known gap, since it was two names: the property `ReferencePath`, and `AssemblySearchPath_UseHintPathFromItem`. Both can keep NUnit's `HintPath` from being read.

## The count that decides if it's worth landing

**No project loses its answer against today's `main`.** I could restore 50 of the 104 projects that I can reach. The same 19 are complete, among them `WoofWare.Expect.Test`, the only one that turns on NUnit's runner.

| | Restored | Complete on `main` | Complete now |
|---|---|---|---|
| The corpus | 17 | 14 | 14 |
| `WoofWare.Myriad` | 5 | 1 | 1 |
| The F# compiler | 28 | 4 | 4 |

My first version of finding 1 did cost `WoofWare.Expect.Test` its answer, twice, for reasons that weren't real. This count is what showed it.

## Known gaps

- `-r:` in `OtherFlags`.
- A target in the place of one of the SDK's that doesn't itself write these items, such as `ResolveReferences`.
- A task output that writes a property whose name is worked out during the build. `Nerdbank.GitVersioning` does this for its own names.
- A project that isn't restored (#1029).

## How it's known

`reference_items_msbuild_diff` takes about 40 seconds.

- 24 small projects are built as far as the compiler's arguments, among them each of the four findings. Where we're sure, the DLLs must be equal. Where we shouldn't be, there must be a doubt.
- The properties and item types are worked out from the installed SDKs' own targets, and each must be doubted, in every way that a project can write it.

NUnit's package in that test is a copy that has its real build file, since the real one isn't available offline. The real one is `WoofWare.Expect.Test`, checked by hand before this round.

I undid each of 28 new or changed parts by itself, and a test fails for each.

## The fresh reviewer

It compared about 130 projects with real builds, most of them with packages from nuget.org. The two exceptions held, apart from two contrived ways to put another adapter first, which now get no answer: a web project with one in `wwwroot`, and `EnableDefaultNoneItems` from the environment.

**It found what my count of 50 projects couldn't.** That version cost four kinds of ordinary project their right answers. Three have them back, and I checked each against its real build:

- **libraries and programs that are trimmed or AOT-compiled** (`IsTrimmable`, `IsAotCompatible`, `PublishTrimmed`, `PublishAot`);
- **Avalonia 12.** With its private APIs on, `main` is certain and wrong, and now there's no answer;
- **.NET Standard 2.1 with `NETStandard.Library` 2.0.3** among its packages.

Still without an answer: a project that pins `NETStandard.Library` to 2.0.0 or 2.0.1, whose file names its DLLs with a wildcard.

It also found that a project or package could replace one of the SDK's targets, or change a `FrameworkReference` in one. Both are in now.

## Older bugs that it found, each worth an issue

These are on `main` too, and I left them alone.

1. **We miss the whole of ASP.NET Core where it comes through a package or a project.** With only `<PackageReference Include="Giraffe" Version="8.4.1" />`, a build gives the compiler 312 DLLs. We list 172, and are certain. It goes for Falco, Saturn and Serilog.AspNetCore, and for any test project of a web app. `enumerate_target` reads `frameworkReferences` only from the project, and not from each entry of the target. **This is the one that matters.**
2. **We take the newest targeting pack on the disk,** and the build takes the SDK's choice. An older SDK beside a newer pack would show it.
3. **DLLs that a build drops for a newer one of the same name** are still on our list. Most test projects have three. That's #1852, I think.

## Checks

All on `39125be3b`:

| Check | Result |
|---|---|
| fmt, clippy and strict docs for the whole workspace, featureless clippy and docs for `borzoi-msbuild` | pass |
| All tests of `borzoi` | 1277 + 833 pass, 0 fail |
| All tests of `borzoi-msbuild` | 1694 + 467 pass, 0 fail |
| All tests of `borzoi-corpus-diff` and `borzoi-oracle-harness` | pass |
| Sweeps `msbuild` (5) and `lsp` (5) | pass |
| Project gate, all steps | pass, no manifest moved |

`main` has gained five commits since (`70531a8b5`). `git merge-tree` merges them without a conflict, but I haven't tested the two together.

**Not checked:** macOS and Windows.
