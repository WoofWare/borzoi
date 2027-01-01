# `175-step1`: the solution as the scope — the claim, before it's built

**Not ready for review.** `788a03d27` is the version whose scope is the opened folders. I'm changing it in place to what's below. Its own report is further down.

## The claim

**A plain list means that no other project in the solution has a use.** Otherwise the answer is the error that carries the uses.

**Which solutions.** The one that the host names in the initialization option `solution`. Without that, I go up from the folder of the cursor's project as far as the opened folder that it's in, and stop at the first folder with a `.sln` or `.slnx` that lists the project. All in that folder that list it count together.

**Which files.** For an F# project: the evaluated `Compile`, `CompileBefore` and `CompileAfter` items, for each framework that it targets. For a C# project: every `.cs`, `.razor` and `.cshtml` below its folder, and the `Compile` items that it writes itself. There's no graph, no route and no package.

*Corrected: I first said that the evaluated items would do for C# too, since the evaluator was sure of some C# projects. Those turn the SDK's default items off. For an ordinary C# project it isn't sure what the SDK's own `**/*.cs` leaves out. So I take all that's below the folder, which can only be too much: `bin` and `obj`, and what the project removes.*

**When a list is given:**

| | Kinds | A list if |
|---|---|---|
| A | as now | as now, with "no C# or Visual Basic project in the solution has the name" |
| C | functions, values, union cases, types that aren't records | no file of the solution but those that we searched has the name, and C# and Visual Basic don't stand in the way |
| B | everything else | there's no other project in the solution |

A name in the searched files that we didn't list counts only if another project, or another framework, compiles that file too, or if the file has an `#if`. At the moment any other project makes it count.

## The gaps, which give the error for B and C

1. No solution lists the project, or the file is in no project. The text says how to name one.
2. A solution in that folder that we can't read or parse, whether or not it lists the project.
3. A listed project that's missing, can't be evaluated, or whose `Compile` items we aren't sure of, for some framework. For C#, only if it writes `Compile` items itself.
4. A listed project of a kind that we don't read: Visual Basic, C++, and anything but `.fsproj` and `.csproj`.
5. A file of a project that we can't read.
6. A project that may compile more than its `Compile` items say:
   - a target of its own, or of an import outside the packages, in a file that also writes `Compile` items;
   - an `AssemblyAttribute` item, and for C# a `Using` item, since a build makes a source of both;
   - for C#, `.razor` or `.cshtml` in a project file, as those may come from elsewhere.

Gaps 3 to 5 in C# projects, and C# files with the name, also stand in the way of the second half of A.

## What it doesn't cover, and the documentation will say so

- scripts, and projects that no solution in question lists;
- files that a package's targets add during a build (the owner's decision), and what a source generator writes;
- a build that's made on purpose to hide what it compiles, such as by a source file in `OtherFlags`;
- uses that we miss inside the cursor's own project.

## Two figures

**Time.** The first question now has to evaluate the solution's projects, which the server then keeps. On this machine, with two test runs beside it and a debug build:

| | Projects | First question, evaluating alone | Later ones, evaluating alone |
|---|---|---|---|
| PawPrint | 10 | 3.5 s | under 1 ms |
| The F# compiler, `FSharp.slnx` | 21 | 11.3 s | under 1 ms |
| The F# compiler, `VisualFSharp.slnx` | 75 | 29.6 s | 1 ms |

Those are upper limits: in December a quiet machine with a release-like build took 0.4 s for PawPrint's projects and 0.7 s for 18 of the compiler's. Diagnostics evaluates the same projects anyway. I'll measure whole questions on the built version, on a quiet machine.

**Lists kept.** I can't know before it's built, and will fill in the table then. What I expect: `TypeEquality`, `Incremental` and the test projects get many back, from the narrower rule on a file's own places. PawPrint changes little, since its projects really do use each other. The F# compiler still has none, as 27 C# projects of `VisualFSharp.slnx` are gap 3.

## What I chose where you didn't say

- **A file in no project gives the error for B and C.** That includes functions in a script. The uses are in the error all the same.
- **A project outside every opened folder** has no folder to stop at, so only a named solution helps.
- **Solution filters (`.slnf`)** aren't looked for.

---

# `175-step1`, restarted: a list only where no other file can have a use

**Commit:** `788a03d27` on `claude/list-only-where-no-file-can-have-a-use-175`. It's one commit on `main` (`0bd00bcdc`), and needs nothing else of mine. It restarts `claude/say-which-projects-were-not-searched-175` after one round. That branch and `175-maps` are as they were.

## What it promises

**A list from find-references means that no other source file under the opened folders has a use.** It's a promise on files, as the verdict asked. Nothing is evaluated for it. Otherwise the answer is an error that carries the uses, in its text and in full in its data, with every file that stands in the way, why, and on which lines.

| | Kinds | A list if |
|---|---|---|
| **A** | type parameters; locals inside an expression | always |
| **A** | parameters of `let` functions and lambdas; a class's own `let`s; a module's `private` `let`s | no C# or Visual Basic stands in the way |
| **C** | functions, values, union cases, types that aren't records | no F# file has the name, and no C# or Visual Basic stands in the way |
| **B** | everything else, also all that a DLL declares | no other project or source file is there |

For A, the file that declares it must have no `#if`, or none that could hide a use.

**What differs from the verdict:**

- **Record types are in B.** The reviewer found that F#'s find-all-references counts `{ r with Field = 2 }` as a use of the record's type. Our oracle couldn't see that, since `GetAllUsesOfAllSymbols` leaves it out. It now also asks for the related uses (`relatedUses` of `uses-project-batch`), which are of two kinds only: this one, and `x.IsCircle`.
- **An `Extension` attribute stands in the way of C#, like `CompiledName`.** C#'s `new T { 1 }` calls an extension method `Add` without naming it. Both are also looked for in the searched project's own files, which can be outside the folders.
- **C# doesn't stand in the way of a name that it can't write,** such as `` ``my test`` ``. That gave back 176 of 203 sampled lists in PawPrint's tests.
- **Modules** get no answer today, so there's no rule for them.

## What it leaves out (the module's header says so)

- a file outside the folders, and a folder opened later;
- a file that a build will write, until it's there. An `AssemblyAttribute` stands in the way if it's in a file with an extension that such files have, but not in an import with another name, such as `common.xml`;
- files of other kinds, such as XAML and notebooks, and names in strings;
- uses that we miss inside the cursor's own project (#2225). `{ r with … }` is one that I don't think we list there. I haven't looked into it.

## What it costs

Lists / errors, over up to 300 of the symbols that each project exports:

| Project | A | B | C | Before the restart, in all |
|---|---|---|---|---|
| `TypeEquality` | 0/0 | 0/0 | 0/35 | 25/10 |
| `WoofWare.Expect` | 19/0 | 0/1 | 25/28 | 52/21 |
| `WoofWare.Incremental` | 40/0 | 0/1 | 125/410 | 293/283 |
| `WoofWare.LiangHyphenation` | 11/0 | 0/0 | 9/17 | 22/15 |
| `WoofWare.WeakHashTable` | 3/0 | 0/1 | 2/12 | not measured |
| `WoofWare.PawPrint.Domain` | 36/2 | 0/12 | 10/249 | 109/509 |
| `WoofWare.PawPrint` | 77/3 | 0/0 | 39/189 | 273/241 |
| The other 5 of PawPrint's | 66/1 | 0/0 | 7/23 | |
| The 7 test projects | 142/11 | 0/0 | 594/116 | 926/54 |
| The F# compiler (7 projects, about 20 symbols of each) | 0/18 | 0/21 | 0/89 | 0/83 |

- **The price of dropping the project graph:** `Expect` and `LiangHyphenation` have about a tenth fewer lists than before, and `Incremental` and `PawPrint` a third or more. An unrelated project that has the name now counts.
- **B never gives a list in these repositories.** It needs a folder with one project and nothing else.
- **`TypeEquality` has none at all** because it has signature files. There, each name is also in the `.fsi`, and we don't list those places. #2208 would fix that.
- **The F# compiler has none** mainly because eight of its project files have `AssemblyAttribute` items, such as Visual Studio's `ProvideCodeBaseAttribute`.
- **Time:** the median is 4 to 180 ms on the repositories above, and the longest was 0.9 s. On the F# compiler's sources the median is about 0.7 s, and the longest was 2.5 s, with other jobs running. It used to be 2.4 to 3.7 s for the first question.

**Size:** `other_files.rs` has 666 lines without comments, and the handlers about 231 more. That's over your 500 to 600.

## How I know

- **Against F#:** 19 projects that may use a library in every way we know of, with MSBuild's own arguments to the compiler, and all that F#'s find-all-references has. No list leaves a use out, and the test pins which symbols get a list beside each, by A, B or C.
- **Every kind in every place:** 18 kinds of symbol by 19 places for a use (`obj`, a linked folder, a script, an unsaved document, one in a linked folder, an `#if` of its own file, C# with an escape or an ignored character, and so on). Each must give an error if the kind can be used there, and a list if it can't.
- **The hostile library:** every state of a file and every name. It's an error if it can't be read, and the data always serialises.
- **Each reason is named,** in 15 small folders. Others cover a file that's open twice, an untitled document, a library outside the folders, types that are records under an `#if`, and a file of 100,000 lines with the name on each (linear time).
- **Undone:** each of 57 parts breaks a test.

**The fresh reviewer** found seven ways to a wrong list, all real, and all fixed with a test each: the record type; a `CompiledName` outside the folders; an attribute that we took for the SDK's; `App.fsproj.user`; a name right after a byte string (`f "abc"Blimit`); a file that's called just `.fs`; one file open under two names with two texts. Also the line numbers in files with a lone `\r`. I found four more by rereading: the extension methods, an unsaved document in a linked folder, a link that we can't follow, and an untitled document.

Two lost lists that they named are still lost: `this` in a member (any other file has the word), and parameters of methods, which are in B though every use has the name. Both would be easy, and you asked for few rules.

## Checks, on `788a03d27`

Stopped, as the scope changes.

## Two questions for the owner, still open

1. **Is "source files under the opened folders" the right promise?** It's what I built.
2. **Should linked git worktrees inside a folder (`.claude/worktrees`) be skipped?** They aren't. Each has a copy of every name, so beside one, every public function, value, type and union case gets an error. `is_skipped` in `other_files.rs` is the one place to change.

## Follow-ups, filed as issues

None filed yet.
