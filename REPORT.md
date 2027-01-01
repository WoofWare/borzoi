# `hint-path`, for round 2: a package's own `<Reference>` adds its DLL

**Commit:** `f2b5dd01a` on `claude/reference-items-make-references-incomplete`, one commit on `main` (`4f38c3a8b`). It restarts `claude/reference-items-with-hint-paths` after four rounds.

## What you asked for

**No test project loses an answer any more.** Resolved names, over all files:

| Test project | `main` | Without the rule | Now |
|---|---|---|---|
| `WoofWare.Expect.Test`, which has NUnit's runner on | 628 | 364 | **628** |
| `WoofWare.Incremental.Test`, with NUnit's runner, and with MSTest | 9,926 | 6,493 | **9,926** |
| `WoofWare.WeakHashTable.Test`, with NUnit's runner, and with MSTest | 2,081 | 929 | **2,081** |

(`main` has moved since the "without" column, and resolves 9 names fewer in `Incremental.Test`, with or without this change: 9,917.)

In each of them, every DLL that the build gives the compiler is on our list.

**I couldn't pin the 628 in the gate.** The gate only restores its projects, and a test project whose library isn't built is incomplete for that reason alone. And a change to `nix/project-corpus.json` starts the dashboard's series anew. So my test pins what the number stands for: with a package that writes its item as MSTest does, the project is complete, and a type from that DLL resolves.

**Packages that write a `<Reference>`: 14 of the 166 that I read** from nuget.org, out of 175 popular ones that I asked for. I put each in a project for .NET 10, and built up to the references:

| Package | Now | Right? |
|---|---|---|
| `NUnit3TestAdapter` 6.4, `MSTest.TestAdapter` and `MSTest.TestFramework` 4.5, runners on | complete | yes: our list is the build's, DLL by DLL |
| `NETStandard.Library`, the two `Microsoft.NETFramework.ReferenceAssemblies`, `Microsoft.Toolkit.Uwp.Notifications` | complete | yes: no item for .NET 10 |
| `Avalonia`, `Microsoft.Windows.CsWinRT`, `Uno.WinUI` | complete | yes here, but they can write one in a target or under a switch (#2554) |
| `Microsoft.Web.WebView2`, `Microsoft.Graphics.Win2D` | incomplete | yes: on `main` we lack 3 and 1 of their DLLs, and are certain |
| `Unity3D` | incomplete | a needless loss only on a machine without Unity |
| `SharpDX.Toolkit` (2013) | complete | can't say: it doesn't restore |

So of the packages whose items a .NET 10 project gets, MSTest's and NUnit's pass, and WebView2's, Win2D's and Unity's don't. Those write a path into `Include`, with no `HintPath`.

**Every .NET Framework project is incomplete now.** I didn't expect this one. The SDK itself writes `<Reference Include="System" />` and about nine more into each. On `main` we list none of those DLLs, and call the list complete, so it was wrong there. But such a project loses the answers that it had from FSharp.Core and its packages. None of the 50 real projects is one.

## Round 1's findings

| Finding | Now |
|---|---|
| 1. `SubType` and `ReferenceAssembly` change what the compiler gets | The list is turned round. An item may have `HintPath`, `Private`, `CopyToOutputDirectory` and `Visible`, and nothing else. MSTest's has the last two. Real builds show each to be harmless |
| 2. A build keeps one of two DLLs of one assembly | Each DLL that an item adds is compared by its assembly's name with every other. That's where the DLLs are read anyway, so it costs no time |
| 3. The tests lose the devshell's feed | Handed on. The feed's packages are hollow, with their contents in `NUGET_PACKAGES`, so that one goes along as a fallback folder. Nothing comes from nuget.org now |

**MSBuild corrected me twice.** I'd have asked for the DLL's assembly to have the item's name, but a build takes any, unless the item asks for a version. (The file must have it: see the reviewer's break.) And `RequiredTargetFramework="net5.0"` does nothing, as MSBuild reads only a plain number there.

## The bug

We ignored `<Reference>` items, and were certain all the same. With a `<Reference>` to a `Shadow.dll` that has an auto-opened `id`, we said that `id` was FSharp.Core's. The compiler binds it to Shadow's. And MSTest's `TestContext` comes from a DLL that we didn't list.

## The claim

If the evaluated project has a `<Reference>` item, its references are incomplete, unless a file of a restored package wrote every one, and each is one of these:

- **`NETStandard.Library`'s**, for exactly its DLLs on our list. For .NET Standard 2.1 a build drops them for the SDK's newer ones, so there we go by file name.
- **Another package's, which adds its DLL:** its `HintPath` is a DLL in the same package, which is there. The item has that DLL's name, and no other metadata than the harmless ones. No other DLL has that file name or that assembly name, in any case of letters.

Also incomplete: if we can't know the list, or a file outside the SDK gives `Reference` a default by `<ItemDefinitionGroup>`.

## Not claimed

All as on `main`. The commit, the module's text and `AGENTS.md` say so, so that a review can close such a finding:

- an item that only another configuration or platform has, or only with an option in `Directory.Build.rsp`: we serve `Debug` and `AnyCPU`;
- what a target does to the items;
- every other type of item, among them `ReferencePath`, `TransitiveFrameworkReference`, and a DLL among `Content` or `None`, also where a build finds it before a package's DLL of the same name;
- the SDK's properties and switches, such as `AssemblySearchPaths` and `AssemblySearchPath_UseRawFileName`;
- `-r:` in `OtherFlags`;
- projects that aren't restored;
- whether the other DLLs that we list are the right ones.

Issues that I filed: **#2553** (a framework that comes through a package or a project, such as ASP.NET Core with Giraffe) and **#2554** (what a target adds, with the other routes above). Neither had one.

## How it's known

**`reference_items_msbuild_diff`** asks MSBuild for the evaluated `Reference` items and the file that defines each. No target runs but the one that writes them down.

- **The grid:** four writers (the project, `Directory.Build.props`, `Directory.Build.targets`, a package) × 12 operations × four frameworks (.NET 10, .NET Standard 2.0, and 2.1 with and without the 2.0.3 package). That's 192 projects in an ignored run, and 87 in the normal one: all of .NET Standard 2.0's, and a spread of the rest.
- **If we give a list, it's MSBuild's,** in order, with the same file for each item.
- **If we say nothing, MSBuild's list adds nothing:** it's empty, or all 113 of the package's. For 2.1 with the package, each must be the package's own.
- **We do stay silent in every case that should be,** so doubting everything fails.
- **Real builds:** 22 ways to name a DLL, each written by a package for two frameworks, and some by the project too: 50 projects. The test says for each what the compiler gets. Where we don't doubt the references, our list must be that one.

The devshell has no targeting pack for .NET Standard 2.1, so the test packs one from the 2.0.3 DLLs. An evaluation doesn't read them. By hand, with the genuine pack from nuget.org and the 2.0.3 package: the compiler gets 121 DLLs of the pack, and none of the 113.

I undid each of about 27 parts by itself, and a test fails for each. The two tests take a bit over a minute together.

## Two fresh reviewers

**The second saw the rule, and broke it.** If an item has the name of a package's library but points at another DLL, the SDK takes the item away, without a word, and the library stands in for it. We listed the item's DLL and were certain. So the item must have its own DLL's name now. Every item of NUnit's and MSTest's has. The case is in the test. It's unlikely: none of some 1,100 package versions that it read writes such an item.

It also found that a build drops a DLL without an assembly, which we listed. Now that's a doubt. What held: NUnit's adapter in 7 versions and MSTest in 9, runners on and off, for six frameworks, multi-targeted, through projects, with linked and fallback package folders, and under one running server.

What it found and I left: with a `Private` that isn't a boolean, the build fails, and we're certain of a list for it. And some items that no package was seen to write are doubted without need, such as one with `SpecificVersion="False"`.

**The first saw the version without the rule.** It ran about 560 evaluations against MSBuild's own list, 240 of them generated, on SDKs 8, 10 and 11, with test and library packages from nuget.org. **It found no ordinary project with a needless doubt, and no wrong list beyond these:**

| Finding | What I did |
|---|---|
| A project that sets `Configuration` or `Platform` itself, or options in `Directory.Build.rsp`, can have an item that we don't see | We serve `Debug` and `AnyCPU` everywhere, as on `main`. The claim didn't say so, and does now |
| The test couldn't see the order of the items, or duplicates | It compares lists now, with a duplicate among them |
| MSTest's projects become incomplete too, which the commit didn't say | They don't any more |
| A path with two backslashes, or one that's no path, is spelled otherwise than MSBuild's | The comment says so. Such a project is incomplete anyway |
| `NETStandard.Library` 2.0.0 and 2.0.1 write their items in a way that we can't evaluate, so such a project is incomplete | Left: it found two such packages among 290 |
| A `<Reference>` under a condition that we can't evaluate, such as `IsTargetFrameworkCompatible`, makes the project incomplete though it isn't there | Left: that's what the claim says |

## Checks

`14eb87eae` is the same change as `f2b5dd01a`, before the last rebase, which had no conflict.

| Check | On | Result |
|---|---|---|
| fmt, clippy and strict docs for the whole workspace | `f2b5dd01a` | pass |
| All tests of `borzoi` | `f2b5dd01a` | 1,279 + 843 pass, 0 fail |
| featureless clippy and docs for `borzoi-msbuild` | `14eb87eae` | pass |
| Project gate, all steps, and the sweeps `msbuild` and `lsp` | `14eb87eae` | pass, no manifest moved |
| All tests of `borzoi-msbuild`, `borzoi-corpus-diff` and `borzoi-oracle-harness` | the version before | pass. Only files of `borzoi` have changed since |

**Not checked:** macOS and Windows.

## The other branches

Neither #2480 nor `175-step1` needs this, and this needs neither. #2480 adds a doubt at the same place in `resolve_reference_dlls`, and has an older copy of the test helper `real_builds.rs`. So it will have small conflicts when it's taken up again.
