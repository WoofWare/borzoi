# `hint-path`: a question before the review: may a package's own `<Reference>` add its DLL?

**My answer is yes, as part of this change.** Without it, this commit costs a third to a half of all answers in every project that uses MSTest or NUnit's runner. It's `3ab2dede4` on `claude/reference-items-make-references-incomplete`, one commit on `main` (`870379e66`), pushed and ready. I'd hold it back until the rule is in.

## The figures

Resolved names, over all files of the project. "With" is this commit:

| Test project | Without | With | Lost |
|---|---|---|---|
| `WoofWare.Expect.Test`, which has NUnit's runner on | 628 | 364 | **42%** |
| `WoofWare.Incremental.Test`, with NUnit's runner turned on | 9,926 | 6,493 | **35%** |
| the same, with MSTest's packages added | 9,926 | 6,493 | **35%** |
| `WoofWare.WeakHashTable.Test`, with NUnit's runner turned on | 2,081 | 929 | **55%** |
| the same, with MSTest's packages added | 2,081 | 929 | **55%** |

Each one is complete on `main`. What's lost is every answer that leads to a referenced DLL, FSharp.Core's among them, since an incomplete project gives none of those. So the loss is always that share, whatever the package.

**Only the first is as its author wrote it.** I have no real F# project that uses MSTest, so I added MSTest's packages, or the runner's property, to copies of two real test projects, and restored and built them. Of the 50 projects that I could restore, `Expect.Test` is the only one that loses its completeness. `WoofWare.TestingFramework.Test` isn't in this repository's corpus, and I can only read this repository.

## What I think of the rule

Yours was: a `<Reference>` that a file in a restored package's folder wrote, and whose DLL is in that same package, is one that we can add, or leave out knowingly.

**I'd take it with one change: add the DLL, and never leave it out.** MSTest shows why. With its runner on or off, `MSTest.TestFramework` writes an item for `TestFramework.Extensions.dll`. The type `TestContext` is in there, and tests use it. On `main` we don't list that DLL and are certain, so there we're wrong today.

In these builds, what the compiler gets is exactly the DLL that the item's `HintPath` names: NUnit's adapter, or MSTest's extensions.

**I'd make it:**

1. A file of a restored package wrote the item, by the file that defines it, which this commit knows.
2. Its `HintPath`, or its `Include` if that's a path, is a DLL that's there, in the same package.
3. No other DLL on our list has its file name, and no two items have one name. A build can drop one of two such files.
4. Then it goes on our list. Otherwise the references are incomplete, as now.

`NETStandard.Library` keeps its own rule, as its DLLs are on our list already, and for .NET Standard 2.1 a build drops them.

**What it takes:** about 60 lines. The evaluator keeps an item's `HintPath` only for tests today.

**Where it could be wrong:** a build looks among the project's own `Content` and `None` files before it reads the `HintPath`. That's what Codex found in round 3 for NUnit, and it needs somebody to have a DLL called `NUnit3.TestAdapter.dll` of their own. `AssemblySearchPaths` can change the order too. Both would go on the list of what we don't claim, and as a wrong answer they're no worse than `main`'s.

**I'd test it** with a grid like this commit's, over who writes the item and where its DLL is, and with real builds of NUnit's and MSTest's packages. The devshell's NuGet store has neither, so the test would pack small ones that write their items the same way, and I'd check the genuine ones by hand.

If you say yes, I'll put it into this commit.

# The change as it stands

## The bug

We ignored `<Reference>` items, and were certain all the same. With a `<Reference>` to a `Shadow.dll` that has an auto-opened `id`, we said that `id` was FSharp.Core's. The compiler binds it to Shadow's.

## The claim

If the evaluated project has a `<Reference>` item, its references are incomplete, unless every such item was written by the restored `NETStandard.Library`'s own build file and names a DLL that's on our list already.

- **Who wrote it:** each evaluated item now says which file holds its `Include`. For a copy (`@(Other)`) that's the file with the copy, as in MSBuild.
- **Somebody took one away:** for .NET Standard 2.0 the items must be exactly the package's DLLs on our list, so a `Remove` shows.
- **.NET Standard 2.1:** its DLLs are the SDK's. If another package asks for `NETStandard.Library`, the build drops that one's DLLs for the SDK's newer ones of the same names. So there we go by file name, and it makes no difference if one is gone.
- **Undecided:** if we can't know the list, or a file outside the SDK gives `Reference` a default by `<ItemDefinitionGroup>`, the references are incomplete.

## Not claimed

All as on `main`. The commit, the module's text and `AGENTS.md` say so, so that a review can close such a finding:

- an item that only another configuration or platform has, or only with an option in `Directory.Build.rsp`: we serve `Debug` and `AnyCPU`;
- what a target does to the items;
- every other type of item, among them `ReferencePath`, `TransitiveFrameworkReference`, and a DLL among `Content` or `None`;
- the SDK's properties and switches, such as `AssemblySearchPaths` and `AssemblySearchPath_UseRawFileName`;
- `-r:` in `OtherFlags`;
- projects that aren't restored;
- whether the DLLs that we list are the right ones.

Issues that I filed: **#2553** (a framework that comes through a package or a project, such as ASP.NET Core with Giraffe) and **#2554** (what a target adds, with the other routes above). Neither had one.

## How it's known

**`reference_items_msbuild_diff`** asks MSBuild for the evaluated `Reference` items and the file that defines each. No target runs but the one that writes them down.

- **The grid:** four writers (the project, `Directory.Build.props`, `Directory.Build.targets`, a package) × 12 operations × four frameworks (.NET 10, .NET Standard 2.0, and 2.1 with and without the 2.0.3 package). That's 192 projects in an ignored run, and 87 in the normal one: all of .NET Standard 2.0's, and a spread of the rest.
- **If we give a list, it's MSBuild's,** in order, with the same file for each item.
- **If we say nothing, MSBuild's list adds nothing:** it's empty, or all 113 of the package's. For 2.1 with the package, each must be the package's own.
- **We do stay silent in every case that should be,** so doubting everything fails.
- **Real builds:** `Shadow.dll` for two frameworks is doubted, and without it our DLLs are the compiler's.

The devshell has no targeting pack for .NET Standard 2.1, so the test packs one from the 2.0.3 DLLs. An evaluation doesn't read them. By hand, with the genuine pack from nuget.org and the 2.0.3 package: the compiler gets 121 DLLs of the pack, and none of the 113.

I undid each of 14 parts by itself, and a test fails for each. The normal test takes about a minute here.

## The fresh reviewer

It ran about 560 evaluations against MSBuild's own list, 240 of them generated, on SDKs 8, 10 and 11, with test and library packages from nuget.org. **It found no ordinary project with a needless doubt, and no wrong list beyond these:**

| Finding | What I did |
|---|---|
| A project that sets `Configuration` or `Platform` itself, or options in `Directory.Build.rsp`, can have an item that we don't see | We serve `Debug` and `AnyCPU` everywhere, as on `main`. The claim didn't say so, and does now |
| The test couldn't see the order of the items, or duplicates | It compares lists now, with a duplicate among them |
| MSTest's projects become incomplete too, which the commit didn't say | It does, and see the question above |
| A path with two backslashes, or one that's no path, is spelled otherwise than MSBuild's | The comment says so. Such a project is incomplete anyway |
| `NETStandard.Library` 2.0.0 and 2.0.1 write their items in a way that we can't evaluate, so such a project is incomplete | Left: it found two such packages among 290 |
| A `<Reference>` under a condition that we can't evaluate, such as `IsTargetFrameworkCompatible`, makes the project incomplete though it isn't there | Left: that's what the claim says |

## Checks

**`borzoi`'s tests passed (1,276 and 835) on this commit's first version.** Since then I've changed the test, the comments and one condition that was redundant. On the current commit I ran its own tests, and clippy for `borzoi` and `borzoi-msbuild`, and they pass. The full run, the sweeps and the gate are still to do, once the question is answered.

**Not checked:** macOS and Windows.

## The other branches

- **#2480 is on `main` now** and doesn't need this. Both branches add a doubt at one place in `resolve_reference_dlls`, so the second to land has a small conflict there.
- **`175-step1` doesn't need this either.**
