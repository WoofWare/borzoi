# `175-step1`: ready for review. A list only where no other project in the solution has a use

**Commit:** `b4f18666a` on `claude/list-only-where-no-file-can-have-a-use-175`, one commit on `main` (`c4978e4c2`). It restarts `claude/say-which-projects-were-not-searched-175` after one round, and replaces `788a03d27`, whose scope was the opened folders and which nobody reviewed.

## The claim

**A plain list means that no other project in the solution has a use.** Otherwise the answer is an error that carries the uses, in its text and in full in its data, with everything that stands in the way, why, and on which lines.

**Which solution.** The one that the initialization option `solution` names. Without that, I go up from the cursor's project as far as the opened folder, and stop at the first folder with a `.sln` or `.slnx` that lists the project. All there that list it count together.

**Which files.** An F# project's evaluated `Compile`, `CompileBefore` and `CompileAfter` items, for each framework. A C# project's `.cs`, `.razor` and `.cshtml` files below its folder, and the `Compile` items that it writes. There's no graph, no route and no package.

| | Kinds | A list if |
|---|---|---|
| **A** | type parameters; locals inside an expression | always |
| **A** | parameters of `let` functions and lambdas; a class's own `let`s; a module's `private` `let`s | C# doesn't stand in the way |
| **C** | functions, values, union cases, types that aren't records | no other F# file of the solution has the name, and C# doesn't stand in the way |
| **B** | everything else, also all that a DLL declares | there's no other project in the solution |

- For A, the file that declares it must have no `#if`, or none that could hide a use.
- For C, a name in the searched files that we didn't list counts only if another project compiles that file too, or if it has an `#if`.
- **Record types are in B.** F#'s find-all-references counts `{ r with Field = 2 }` as a use of the type. Our oracle left that out. It now gives those uses too (`relatedUses` of `uses-project-batch`).
- **C# doesn't stand in the way** of a name that it can't write, such as `` ``my test`` ``.

## The gaps

1. No solution lists the project, or we know of no project for the file. The text says how to name one. (A still gives a list.)
2. A solution in that folder that we can't read or parse, whether or not it lists the project. The text names it.
3. A listed project that's missing, or whose files we aren't sure of for some framework. For C#, that's any project that writes `Compile` items and leaves the SDK's own on.
4. A listed project that's neither F# nor C#.
5. A file or a folder that we can't read.
6. A project that may compile more than its items say: a target of its own that writes `Compile` items, an `AssemblyAttribute`, and in C# a `Using` item or a Razor file from elsewhere.

**Not covered, and the documentation says so:** scripts; projects that no solution in question lists, such as `analyzers.fsproj`; files that a package's targets add, and what a source generator writes; a build that's made to hide what it compiles, as by a source file in `OtherFlags` (I removed that check, as you asked); uses that we miss inside the cursor's own project.

**Not covered, and only said here:** an abbreviation of `CompiledNameAttribute` that comes from a DLL.

## Lists kept

Lists / errors, over up to 300 of the symbols that each project exports (20 in the F# compiler's). Both columns are over the same symbols.

| Project | Opened folders | **Solution** | of which A | B | C |
|---|---|---|---|---|---|
| `TypeEquality` | 0/35 | **24/11** | 0/0 | 0/0 | 24/11 |
| `WoofWare.Expect` | 44/29 | **52/21** | 19/0 | 0/1 | 33/20 |
| `WoofWare.Incremental` | 165/411 | **285/291** | 40/0 | 0/1 | 245/290 |
| `WoofWare.LiangHyphenation` | 20/17 | **20/17** | 11/0 | 0/0 | 9/17 |
| `WoofWare.WeakHashTable` | 5/13 | **5/13** | 3/0 | 0/1 | 2/12 |
| `WoofWare.PawPrint.Domain` | 46/263 | **54/255** | 38/0 | 0/12 | 16/243 |
| `WoofWare.PawPrint` | 116/192 | **170/138** | 80/0 | 0/0 | 90/138 |
| The other 5 of PawPrint's | 73/24 | **74/23** | 67/0 | 0/0 | 7/23 |
| The 7 test projects | 736/127 | **823/40** | 152/1 | 0/0 | 671/39 |
| The F# compiler (7 projects) | 0/128 | **1/127** | 1/17 | 0/21 | 0/89 |

- **`analyzers.fsproj` no longer blocks anything,** as no solution here lists it.
- **What's left is nearly always a name that another project really writes.** In `Incremental`, that's 283 of 291.
- **The F# compiler still has none,** because of `AssemblyAttribute` items in its projects (gap 6), and because `fsc` and `fsi` compile files from outside their own folders. We know of no project for such a file and search it alone (#104), so that's gap 1.

## Time

With a release build and nothing else running. The first question evaluates the solution's projects, which the server then keeps. The cursor's own project was loaded beforehand.

| | Projects | First question | Later ones, median | Longest |
|---|---|---|---|---|
| The five smaller repositories | 2 to 3 | 0.04 to 0.10 s | 2 to 8 ms | 14 ms |
| **PawPrint** | 10 | **0.33 to 0.40 s** | 23 to 43 ms | 75 ms |
| The F# compiler | 75 and fewer | 3.3 to 3.8 s | 0.33 to 0.39 s | 0.39 s |

PawPrint is well under your second. A project that targets several frameworks costs more on later questions too, since only one of them is kept.

**Size:** `other_files.rs` and `solution.rs` have about 870 lines without comments, and the rest of the product code about 300 more. That's more than your 500 to 600.

## How I know

- **Against F#:** 19 projects that may use a library in every way we know of, with MSBuild's own arguments to the compiler, and all that F#'s find-all-references has. No list leaves a use out, and the test pins which symbols get a list beside each.
- **Against `dotnet sln list`:** 18 solution texts. We read the same projects or none: `.sln` with backslashes, `.slnx`, folders, oddly written lines, a wrong root, and so on.
- **Against MSBuild:** the files of an F# project with two frameworks are exactly `-getItem`'s. Those of a C# project are all of MSBuild's, and `bin` and `obj` besides. It has linked folders and a loop of links.
- **Your new dimensions:** several solutions in a folder; one further up; one that lists the project and one that doesn't; a worktree with a copy of it all, which changes nothing; a linked file from outside; a listed project that's missing; a solution that can't be read; a named one, also by a relative path.
- **Every kind in every place:** 18 kinds of symbol by 16 places for a use. Each must give an error if the kind can be used there, and a list if not.
- **The hostile library:** every state of a file and every name, in a C# project, and the error always serialises.
- **Undone:** each of 79 parts, one at a time, breaks a test. Six didn't at first. Two were redundant and are gone, and four got a sharper case.

**No fresh reviewer has seen the solution part,** as subagents have to wait. One did review the version before, found seven ways to a wrong list, and each has a fix and a test that still hold here. Rereading the new part myself, I found one more: a linked folder in a C# project.

## Checks, on `b4f18666a`

All pass: `cargo fmt`, clippy, and the gate's two steps that involve the handlers, `resolution` and `corpus-diff-tests`.

On the same base, before three small amendments (two to the gate's harness, and one field of a trace): clippy on the whole workspace, strict rustdoc, the gate's other six steps, the 102 tests of `borzoi` that have to do with references, and 361 unit tests.

On an older `main`, with the same product code but for that field: all tests of `borzoi` (1,293 and 869) and the sweeps `lsp`. Before that: all tests of `borzoi-corpus-diff` and `borzoi-oracle-harness`, and, with the oracle's change, of `borzoi-sema` (382 and 1,973). I didn't run `cst`'s or `print`'s tests, whose oracle operations I haven't touched.

**What the full runs found:**

- My first change to `fcs-dump` broke `xmldoc-batch`, which had an argument too few. Fixed.
- The existing reference tests have no solution, so they all got the new error. They now name `tests/alone.slnx`, a solution without projects, as a host could.
- The gate's handler check got the error too. It now reads the uses from the error's data and grades them like a list, so F# checks them too. Its manifest hasn't moved.

## What I chose where you didn't say

- A file in no project gives the error for B and C, and that includes functions in a script. The uses are in the error all the same.
- A project outside every opened folder has nowhere to stop, so only a named solution helps.
- Solution filters (`.slnf`) aren't looked for.

## Follow-ups

- #2622: leave out the projects that can't reach a symbol (the graph, as an improvement with a proof)
- #2623: `AssemblyAttribute` items that use nothing of ours
- #2624: `CompiledName` and `Extension` on other symbols
- #2625: Visual Basic, and C# projects that write `Compile` items

Not filed: `this` in a member counts as a value that any file could use, and parameters of methods are in B though every use has the name. Both cost lists, and both would be easy. I kept to the kinds that you listed.
