# `hint-path`, for round 3: two exact shapes, and nothing else

**Commit:** `74372f438` on `claude/reference-items-make-references-incomplete`, one commit on `main` (`71dcd6d9b`). It restarts `claude/reference-items-with-hint-paths` after four rounds, and has had two.

## Round 2's findings

| Finding | Now |
|---|---|
| 1. A name with a version, and a file of just that name | The name must be simple: ASCII letters, digits, `.`, `_` and `-` |
| 2. `..` through a link: MSBuild and we open different files | The path is normalised once, as text, which is what MSBuild does. Only that value exists afterwards |
| 3. Anything in a package called `NETStandard.Library` counts as replaced | Only what the published 2.0.3 writes counts: see below |

**An item of `NETStandard.Library` has another shape than you wrote.** The real package puts each DLL's path into `Include` and writes no `HintPath`. Its metadata are `Private`, `Visible`, `NuGetPackageId`, `NuGetPackageVersion` and `Facade`. So that's the shape. I also ask for the version 2.0.3: otherwise a local package of that name with newer DLLs would be the next hole, as a build might keep those and drop the framework's.

**The hostile library found one more.** With `…/Extra.dll/`, MSBuild finds nothing, and Rust's path type drops the last slash, so we listed the DLL. Now the text itself must end in `/`, the name and `.dll`.

## What it costs: nothing

- **The 50 projects, and one more:** each gives exactly as many answers with the rule as without it, and the same ones are complete.
- **The test projects:** `WoofWare.Expect.Test` has its 628 answers. The copies of `WoofWare.Incremental.Test` and `WoofWare.WeakHashTable.Test`, with MSTest or with NUnit's runner, have as many as without them: 9,917 and 2,081.
- **The genuine packages:** three versions of `NUnit3TestAdapter` (4.6 to 6.4), four of `MSTest.TestFramework` (2.2 to 4.5) and two of `MSTest.TestAdapter`, runners on. Each is complete, and our list is the build's, DLL by DLL.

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

## The bug

We ignored `<Reference>` items, and were certain all the same. With a `<Reference>` to a `Shadow.dll` that has an auto-opened `id`, we said that `id` was FSharp.Core's. The compiler binds it to Shadow's. And MSTest's `TestContext` comes from a DLL that we didn't list.

## The claim

If the evaluated project has a `<Reference>` item, its references are incomplete, unless every such item has one of these two shapes:

**1. What the published `NETStandard.Library` 2.0.3 writes.** It adds nothing.
- The package's own file wrote it, and the package is version 2.0.3.
- `Include` is the path of a DLL with a simple name in the folder `ref` beside that file.
- It has the `NuGetPackageId` `NETStandard.Library`, and otherwise at most `Private`, `Visible`, `NuGetPackageVersion` and `Facade`.
- Together these DLLs are exactly the package's on our list. For .NET Standard 2.1, where the SDK's newer ones replace them, each must have the file name of one on our list.

**2. What MSTest's and NUnit's packages write.** It adds its DLL.
- A restored package's own file wrote it.
- `Include` is a simple name, `X`, and `HintPath` ends in `/X.dll`, a file in the same package.
- Otherwise it has at most `Private`, `CopyToOutputDirectory` and `Visible`.
- No other DLL on our list has that file name or that assembly name, in any case of letters.

Everything else is incomplete, also if we don't know the list or all of an item's metadata, or a file outside the SDK gives `Reference` a default by `<ItemDefinitionGroup>`. `AGENTS.md` says that a shape may be widened only with a real package that needs it and a real build that shows what comes of it.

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
- **Real builds:** 22 ways to name a DLL, written by a package, and the accepted ones also by the project and for .NET Standard. The test says for each what the compiler gets. Where we don't doubt the references, our list must be that one.
- **Hostile names and paths,** from the hostile library, `DotDotThroughLink` among them, where another DLL lies at the link's `..`. The normal run has one of each family, and an ignored one has all 125. Of 12 families we're sure, and our DLLs are the build's. That list is pinned.

The devshell has no targeting pack for .NET Standard 2.1, so the test packs one from the 2.0.3 DLLs. An evaluation doesn't read them. By hand, with the genuine pack from nuget.org and the 2.0.3 package: the compiler gets 121 DLLs of the pack, and none of the 113.

I undid each of the 14 parts of the two shapes, one at a time, and each breaks a test. Two didn't at first: one got a case (an item with metadata that only the other shape may have), and the other was redundant and is gone. The three tests take about 80 seconds together.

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

On `74372f438`: `cargo fmt`, clippy on the whole workspace, all tests of `borzoi-msbuild` (1,693 and 467) and the tests of this rule, the sweeps `msbuild` and `lsp`, and the whole project gate. All pass. Four gate steps failed at first because my disk was full, and passed when I ran them again.

On `c10b5a645`, which differs in one redundant line of product code and one unit test: the featureless clippy, both strict rustdoc runs, and all tests of `borzoi` (1,288 and 847), `borzoi-corpus-diff` and `borzoi-oracle-harness`. All pass.

`main` has moved on by five commits since. I haven't rebased.

**Not checked:** macOS and Windows.

## The other branches

Neither #2480 nor `175-step1` needs this, and this needs neither. #2480 adds a doubt at the same place in `resolve_reference_dlls`, and has an older copy of the test helper `real_builds.rs`. So it will have small conflicts when it's taken up again.
