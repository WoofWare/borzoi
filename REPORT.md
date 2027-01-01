# `2480`: a project's references in the compiler's order

**Commit:** `e1bb73afa` on `claude/references-in-build-order-2480`, one commit on top of `hint-path`'s `39125be3b`. It replaces what Codex saw in round 1.

## Round 1's findings

| Finding | Now |
|---|---|
| 1. Two packages' `Same.dll`, and the build drops the one that we keep | Always a doubt if the two hold different assemblies, whatever they could open. The test now has a C# one of a later version, and checks that the build does drop the other |
| 2. A letter outside ASCII makes us read every DLL | Nothing is read for it. It's a doubt if two neighbours first differ in such a letter |
| 3. The swap before the last read isn't tested any more | The points are worked out from the order, with the order's own code |
| 4. No row in `boundaries.tsv` | There, with the files' names as its dimension. The test has a library called `x_y z-1` and one called `école` |

`Opener` is gone, and with it the question of which DLL could open a module.

**None of the 50 projects becomes incomplete,** and none has a DLL with a letter outside ASCII in its name. The same 19 are complete as on `main`.

## The bug

If two referenced DLLs each open a module for everybody (`[<assembly: AutoOpen("…")>]`), F# uses the later one's names. We read the DLLs in an order of our own, so with `1/Zeta.fsproj` and `2/Alpha.fsproj`, each with a `hello` that opens itself, we said `Alpha` and the program printed `Zeta`.

## The order

1. A build sorts the references by file name and then by path, ignoring case. What they are and how the project lists them make no difference.
2. The compiler reads **FSharp.Core first**, then the framework's, then the rest. The framework's are the ones in a folder called `Microsoft.NETCore.App.Ref`, in the folder of `netstandard.dll`, or with a name on the compiler's list of 169 system assemblies.

A test holds my copy of that list to the compiler's own source. The #1852 session found the same names in every installed compiler from 8.0 to 11.0.

A DLL that a package and the framework both list is now in our list once.

## When we say that we don't know

- Two files have one name in any case, and hold different assemblies or are both **projects'** DLLs. A build keeps one of them.
- The order turns on a letter outside ASCII.

Only files of one name are read for this, to see which assembly each holds.

**I didn't take the simpler rule that you offered.** I measured it: no DLL from outside the framework may have a framework file name. Packages like `System.Collections.Immutable` break that, so it would have cost every test project and most of PawPrint their answers.

## What you asked me to report

- **Another order:** 49 of the 50 projects that I could restore. In none of them do two DLLs that open a module change places, so no name can change. None became incomplete.
- **Manifests:** `project_corpus.txt` and the others of the gate didn't move.

**The two that moved are `package_swaps.txt` and its deep twin.** They pin what a long-lived server says when a package folder is swapped in the middle of a request, against a fresh server. F# has no side in those: `AGENTS.md` puts them out of scope. They moved because they list the DLLs in order, and because they swap folders "at the Nth read", which is now another DLL's.

Only one kind of swap has another number of wrong cells than `main` pins, and it had wrong ones before:

| Wrong cells | `main` | Now |
|---|---|---|
| a longer way to the .NET folder | 9 | 17 |
| a longer way to the package folder | 15 | 15 |
| the same two, in the deep manifest | 226 and 246 | 214 and 246 |

In round 1 the package folder's had 13 and 230: the missing ones are those that Codex noticed.

That test also had one floor for cache hits over all kinds of swap, which the second reads were propping up. It has a floor for each kind now.

## How it's known

`reference_order_msbuild_diff`, on real builds:

- **The list:** every pair of 13 libraries, on one framework each, and on both in an ignored run, and all of them together with and without ASP.NET. They're packages and projects, before and after FSharp.Core, in both cases of letters, one with a system assembly's name, and two packages whose DLL is `Same.dll`. Our whole list must be the compiler's, DLL by DLL.
- **The program:** for the pairs that you named, and more, the program's own output says which library's `id` it called, and ours must be that one.

I undid each of ten parts by itself, and a test fails for each.

## The fresh reviewer

It built 85 projects. It found two breaks of mine:

- **FSharp.Core comes first, wherever it is.** (My own test had already told me that it comes before the framework's.)
- **A hole in my argument.** I'd checked only neighbours, and a DLL that opens nothing can stand between two that do. (The shorter rule of this round doesn't ask what a DLL opens, so the question is gone.)

Fixed, each with a test. It also found that a build drops one of two packages' files of one name, which is why we now doubt those.

**It found something bigger that isn't new:** we lose a library's auto-opened module if another library adds to its namespace, and answer with FSharp.Core's name. That's on `claude/cloud-report/2480-auto-opens`, with small projects. It's name lookup, so I left it.

## Checks

All on `5ecd81c87`. The pushed commit differs from it only in how many cases the order test runs, and in that test's row of the table. That test, its wide run and clippy for `borzoi` pass on the pushed commit:

| Check | Result |
|---|---|
| fmt, clippy and strict docs for the whole workspace, featureless clippy for `borzoi-msbuild` | pass |
| All tests of `borzoi` | 1282 + 835 pass, 0 fail |
| All tests of `borzoi-corpus-diff` and `borzoi-oracle-harness` | pass |
| The package-swap tests, deep ones too | 16 pass |
| Sweeps `lsp` (5) | pass |
| Project gate, all steps | pass, no manifest moved |

`borzoi-msbuild`'s own tests pass on `hint-path`'s commit, and this one doesn't touch that crate.

`main` has gained five commits since (`70531a8b5`). `git merge-tree` merges them without a conflict, but I haven't tested the two together.

`reference_order_msbuild_diff` takes about a minute and a half here, beside other work. Each pair runs on one framework, and an ignored run has every pair on both.

**Not checked:** macOS and Windows, .NET Framework, and C# project references.
