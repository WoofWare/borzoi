# `2480`: a project's references in the compiler's order

**Commit:** `5e6e4df75` on `claude/references-in-build-order-2480`, one commit on top of `hint-path`'s `7c536f450`.

## The bug

If two referenced DLLs each open a module for everybody (`[<assembly: AutoOpen("…")>]`), F# uses the later one's names. We read the DLLs in an order of our own, so with `1/Zeta.fsproj` and `2/Alpha.fsproj`, each with a `hello` that opens itself, we said `Alpha` and the program printed `Zeta`.

## The order

1. A build sorts the references by file name and then by path, ignoring case. What they are and how the project lists them make no difference.
2. The compiler reads **FSharp.Core first**, then the framework's, then the rest. The framework's are the ones in a folder called `Microsoft.NETCore.App.Ref`, in the folder of `netstandard.dll`, or with a name on the compiler's list of 169 system assemblies.

A test holds my copy of that list to the compiler's own source. The #1852 session found the same names in every installed compiler from 8.0 to 11.0.

A DLL that a package and the framework both list is now in our list once.

## When we say that we don't know

- Two **projects'** DLLs have one file name in any case. A build keeps one of them.
- Two **libraries'** files have one name and hold different assemblies, and both could open a module. A build can drop one.
- The order turns on a letter outside ASCII, between two DLLs that could both open a module.

"Could open a module" is certain and cheap: the DLL refers to FSharp.Core, which has the attribute. It's asked only in the last two cases.

**I didn't take the simpler rule that you offered.** I measured it: no DLL from outside the framework may have a framework file name. Packages like `System.Collections.Immutable` break that, so it would have cost every test project and most of PawPrint their answers.

## What you asked me to report

- **Another order:** 49 of the 50 projects that I could restore. In none of them do two DLLs that open a module change places, so no name can change. None became incomplete.
- **Manifests:** `project_corpus.txt` and the others of the gate didn't move.

**The two that moved are `package_swaps.txt` and its deep twin.** They pin what a long-lived server says when a package folder is swapped in the middle of a request, against a fresh server. F# has no side in those: `AGENTS.md` puts them out of scope. They moved because they list the DLLs in order, and because they swap folders "at the Nth read", which is now another DLL's:

- **Most lines** list the same DLLs in another order.
- **Wrong cells:** in the normal one 95 became 101 (8 new, 2 gone), in the deep one 582 became 554 (68 new, 96 gone). All are in the two kinds of swap that already had wrong cells.
- **Fewer cells** in the kind where a package and the framework list the same DLLs, since each is read once.

That test also had one floor for cache hits over all kinds of swap, which the second reads were propping up. It has a floor for each kind now. No package lost caching: I compared the counts, kind by kind.

## How it's known

`reference_order_msbuild_diff`, on real builds:

- **The list:** every pair of 11 libraries, both ways round and on two frameworks, and all of them together with and without ASP.NET. They're packages and projects, before and after FSharp.Core, in both cases of letters, one with a system assembly's name, and two packages whose DLL is `Same.dll`. Our whole list must be the compiler's, DLL by DLL.
- **The program:** for the pairs that you named, and more, the program's own output says which library's `id` it called, and ours must be that one.

I undid each part by itself, and a test fails for each.

## The fresh reviewer

It built 85 projects. It found two breaks of mine:

- **FSharp.Core comes first, wherever it is.** (My own test had already told me that it comes before the framework's.)
- **A hole in my argument.** I'd checked only neighbours, and a DLL that opens nothing can stand between two that do.

Fixed, each with a test. It also found that a build drops one of two packages' files of one name, which is why we now doubt those.

**It found something bigger that isn't new:** we lose a library's auto-opened module if another library adds to its namespace, and answer with FSharp.Core's name. That's on `claude/cloud-report/2480-auto-opens`, with small projects. It's name lookup, so I left it.

## Checks

All on `5e6e4df75`, on top of `hint-path`'s commit, unless it says otherwise:

| Check | Result |
|---|---|
| fmt, clippy, featureless clippy for `borzoi-msbuild`, strict docs | pass |
| All tests of `borzoi` and `borzoi-corpus-diff` | 1273 + 833 and 105 + 47 pass, 0 fail |
| The package-swap tests, deep ones too | 16 pass |
| Sweeps `msbuild` (5) and `lsp` (5) | pass |
| Project gate, all steps | pass, no manifest moved |
| All tests of `borzoi-msbuild` and `borzoi-oracle-harness` | pass on `b0bd2d9ed`, before the last rebases. This commit doesn't touch either |

`main` has gained three commits since (`6688e4816`). This merges with them without conflicts, but I haven't tested the two together.

**Not checked:** macOS and Windows, .NET Framework, and C# project references.
