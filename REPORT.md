# `2480`: a project's references in the compiler's order

**Commit:** `06dc47757` on `claude/references-in-build-order-2480`, one commit on `main` (`870379e66`). **It doesn't need `hint-path` any more,** so the two can land in either order. Both add a doubt at one place in `resolve_reference_dlls`, so the second has a small conflict there.

**It waits, as you decided.** It changes no answer in the real projects that I have.

## Text for the issue

> The order of the DLLs changes no answer in 50 real projects. I compared all 222,642 names that we resolve in them, each with the DLL it goes to, in our order and in the compiler's. They're the same. So this bug is real, but so far it shows only in projects made for it: two referenced libraries must each open a module for everybody, with the same name in both.
>
> The 50 are the ones that I could restore: 17 from Smaug123's and G-Research's repositories, 5 of Myriad's, and 28 of the F# compiler's own. In 31 of them our references are incomplete for other reasons, so there we give no answer that leads to a DLL, and the order can't show.
>
> There's a fix on `claude/references-in-build-order-2480` (`06dc47757`), on `main` of 1 January 2027 (`870379e66`). It puts the DLLs in the compiler's order, and says that the references are incomplete where the order can't be known. Its tests, the sweeps and the project gate pass. It has had two rounds of review, and the second round's three findings are fixed but not reviewed again. It's parked until a real project needs it.

## Round 2's findings

| Finding | Now |
|---|---|
| 1. Files of one name are only seen as neighbours | One map over the whole list, by the name without its case |
| 2. The compiler looks for `Microsoft.NETCore.App.Ref` in the path as written | It's a doubt if a project's path as the reference spells it and the resolved one disagree on that name. Packages' and the framework's paths we have as the build writes them |
| 3. C# projects sort by our cache's hash | It's a doubt if there is one. The real name isn't at hand there |

**Finding 1 needed one more step.** My first rule was: two files of one name in two places of the order are a doubt. That cost `WoofWare.PawPrint.Performance` 159 answers, as a package brings one of .NET's DLLs there. But a build keeps the one of the higher assembly version, and so does our list of types. So it's a doubt only if the versions are equal. Real builds with an older and a newer `System.Formats.Tar` hold it to that.

**Finding 3 costs more than the order:** an incomplete project gives no answer that leads to a referenced DLL. No test and no manifest moved with it, and no host has C# references on today. Before one does, the sidecar should hand over the real names (#2279 is where that is turned on).

## The bug

If two referenced DLLs each open a module for everybody (`[<assembly: AutoOpen("…")>]`), F# uses the later one's names. We read the DLLs in an order of our own, so with `1/Zeta.fsproj` and `2/Alpha.fsproj`, each with a `hello` that opens itself, we said `Alpha` and the program printed `Zeta`.

## The order

1. A build sorts the references by file name and then by path, ignoring case. What they are and how the project lists them make no difference.
2. The compiler reads **FSharp.Core first**, then the framework's, then the rest. The framework's are the ones in a folder called `Microsoft.NETCore.App.Ref`, in the folder of `netstandard.dll`, or with a name on the compiler's list of 169 system assemblies.

A test holds my copy of that list to the compiler's own source. The #1852 session found the same names in every installed compiler from 8.0 to 11.0.

A DLL that a package and the framework both list is now in our list once.

## When we say that we don't know

- Two files have one name in any case, and hold different assemblies, or are both **projects'** DLLs, or are one version of an assembly in two places of the order.
- The order turns on a letter outside ASCII.
- A project's folder has the name of the framework's in only one of its two spellings.
- There's a C# project's DLL.

Only files of one name are read for this, to see which assembly each holds.

## Manifests

`project_corpus.txt` and the others of the gate didn't move.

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

- **The list:** every pair of 14 libraries, on one framework each, and on both in an ignored run, and nearly all of them together with and without ASP.NET. They're packages and projects, before and after FSharp.Core, in both cases of letters, one with a system assembly's name, two packages whose DLL is `Same.dll`, and one whose DLL has .NET's `System.Formats.Tar.dll` as its name. Our whole list must be the compiler's, DLL by DLL.
- **Versions:** an older and a newer `System.Formats.Tar` than .NET's, each with two other libraries.
- **The folder's name:** a project that's reached through a link called `Microsoft.NETCore.App.Ref`.
- **The program:** for the pairs that you named, and more, the program's own output says which library's `id` it called, and ours must be that one.

I undid each of 17 parts by itself, and a test fails for each. The test of the list takes about a minute and three quarters here beside two other jobs, and the one of the programs about three minutes. They run side by side.

## The fresh reviewer, in round 1

It built 85 projects. It found two breaks of mine:

- **FSharp.Core comes first, wherever it is.** (My own test had already told me that it comes before the framework's.)
- **A hole in my argument.** I'd checked only neighbours, and a DLL that opens nothing can stand between two that do. (The shorter rule of this round doesn't ask what a DLL opens, so the question is gone.)

Fixed, each with a test. It also found that a build drops one of two packages' files of one name, which is why we now doubt those.

**It found something bigger that isn't new:** we lose a library's auto-opened module if another library adds to its namespace, and answer with FSharp.Core's name. That's on `claude/cloud-report/2480-auto-opens`, with small projects. It's name lookup, so I left it.

## Checks

All on `06dc47757`:

| Check | Result |
|---|---|
| fmt, clippy and strict docs for the whole workspace | pass |
| All tests of `borzoi` | 1,280 + 835 pass, 0 fail |
| All tests of `borzoi-corpus-diff` and `borzoi-oracle-harness` | pass |
| Sweeps `lsp` (5), the deep package swaps among them | pass |
| Project gate, all steps | pass, no manifest moved |

This change doesn't touch `borzoi-msbuild`. `main` has gained two commits since (`814728031`). They merge without a conflict, and I haven't tested them together.

**Not checked:** macOS and Windows, .NET Framework, and a host with C# references on beyond the tests.
