# #2467: names after an `open` of a module with a signature file (restart, stopped at round 5)

Branch `claude/signature-opens-by-file-2467`, commit `9c118ddb851777708b46381871410df0cf890c7c`, on `main` at `2142bee41`.

It restarts `claude/parked-open-of-a-signature-module-2467`, which took three rounds. This is the second verdict's rule, in its
simplest form.

**In F#'s own source, 20,028 more names have an answer (971,633 to 991,661), and none lost one.** That's each folder resolved as if
it were a project, with this change and with `main` at the base. F# doesn't grade those answers, as a folder isn't a real project.

**My earlier figure, 16,384, was too low.** For it I had switched off only the barrier, and 3,644 names come from another part: a
type with a static member and any attribute, say `[<Struct>]`, no longer counts as one that may open itself, unless an attribute
has another name. That part was in round 4's commit too, but my report didn't say what it gives.

## Round 5, and your rule for the references

I've stopped, and the branch is as you reviewed it. Findings 1 and 2 are real: I ran both, and we say the program's `size` where F#
takes the DLL's.

**Finding 1 is a gap that I knew of and didn't connect.** My generator never lets a DLL's module at the root open itself, because
of a bug of `main` (the last one in issue 2). The header of the test doesn't say so, and nor did my report. So "no new wrong answer"
never covered that case. Nor did it ever make a DLL's namespace at the root with the name of a project's module.

**Your rule costs 0 of the 20,028 names.** I counted with a stand-in for `LibraryNames`: every name in .NET's reference DLLs and
FSharp.Core (8,311: namespaces, modules, types, a module's values, union cases). Some `open`s do hit it, mostly
`LanguagePrimitives.IntrinsicOperators` and `Common`, but `List` and `Seq` are hardly ever opened. Counting only modules and
namespaces (260 names) costs 0 too, so "any kind of thing" is free there. That source is read by folder, against those DLLs only,
so a project with many references can lose more. I can't count that here.

**It fixes both findings.** I tried a DLL's nested module, its namespace at the root and its namespace in another one, each beside
three kinds of `M.fsi`. The pushed code is wrong in 9 of 9, and with the rule we give no answer in 9 of 9.

**I see no hole in the idea:** whatever an `open` opens has the path's last name, unless it's an abbreviation, and those are already
as on `main`. But it needs four things of `LibraryNames`, which I haven't read:

1. It has to know **namespaces**, every part of their paths, as `P` in `Deep.P`. Finding 2 is one. Values, cases and types alone
   wouldn't do.
2. **Modules by their F# names, at any depth:** `List`, not `ListModule`.
3. **Internal ones too,** if the DLL makes the project its friend. Or it says "can't be sure".
4. **"Can't be sure"** also if a reference is missing or a part of it couldn't be read.

**Finding 3:** right, none of the five places that I grade in looks at `completeness_failures`. I haven't run them with the check.

**For a next try,** the generator should make root modules in a DLL that open themselves, and DLL namespaces with a project
module's name. It would have found both.

## What it does

After `open Logging`, where the project has a `Logging.fsi`, no unqualified name in the rest of the file had an answer, not even
`|>` or `Some`. **Now an earlier name keeps its answer unless the signature spells it anywhere.**

- **Operators** count only where they're used as a name, by their compiled names. Otherwise a `=` or `*` anywhere would do.
- **The function of an active pattern** (a name that starts with `|`) never keeps its answer.
- **The barrier is full, as on `main`,** if the signature has:
  - a syntax error
  - punctuation as a name, as `([])`
  - a name in double backticks with a `|` in it
  - a type that opens itself, which may also be in its `.fs`
  - an attribute that the project gives another meaning
- **Also full:** two signatures for one module, and the 65th signature in a scope.
- **As on `main`, new in this round:** if another module of the project has the last name of the path, or the path starts with an
  abbreviation (see below).

**Not covered: namespaces.** An `open` of one that holds a signatured `[<AutoOpen>]` module, or being in that namespace, still
hides every earlier name, also where the file opens its own namespace again (`replay_own_namespace_fold`). That costs
answers. The commit message says so, and gives the second change as the place for it.

## Round 4

**1, the wrong name: fixed your way, and it costs no answer there.** F# opens every module that a path can mean. Now the barrier
is full if any other module of the project has the path's last name: in a signature, in a file without one, nested at any depth, a
whole file, a file's own name, or in the program itself. Whether it's in scope isn't asked. That's a count for each name, kept as
the files are read. Seven places of the other
module, and two abbreviations, are in `an_open_hides_every_name_if_another_module_has_its_name`.

**2, the namespace:** in the commit as not covered, as above.

**The search, `signature_open_chain_diff`.** It makes random libraries of two to four files, at times with one in a DLL. Modules of
a few names stand at the root, in a namespace, in another module or in one that opens itself. Some are `private`,
`[<RequireQualifiedAccess>]` or missing in the signature. Programs in and outside those namespaces open up to three paths, some
by an abbreviation, and use every name after each. F# judges each use, with a build of the project in which every signature hides
everything as the other side. A wrong answer that the other side doesn't give fails the test.

It found one more kind of wrong answer, fixed:

- **An `open` of a module that we thought had nothing hidden** raised no barrier, but a module inside can open itself unlisted.
  Now each `open` of a module with a signature hides what that spells.

An `open` through an abbreviation is also as on `main`. I first made its barrier always full, but that took away an answer that
`main` gives in a project without a signature, and a test of `main` caught it.

**With the final rule: 40 seeds, 470,664 uses, no new wrong answer** (but see round 5 for what it never made). Seeds 41 to 80 were clean with a rule that differed only for
abbreviations. The normal suite runs one seed of 60 libraries in 50 seconds, and two variables in the file's header give others.

**What it can't tell:** it doesn't count a wrong answer that `main`'s barrier gives too, or gives once an earlier `open` is left
out and F# still says the same. An earlier full barrier used to hide some of these by luck, so a program can now show one where it
had no answer before: 22 uses in 60 seeds, about 700,000 uses. They're `main`'s
separate bugs, and their texts are at the end. It also skips one kind that the grid pins: a
name again in a module further inside the same signature.

**Price in the grids:** if the opened module is in another one, a name of the program that the signature spells now has no answer,
in 23 + 23 uses. F#'s own source loses nothing by it. 7 + 7 uses that were wrong have no answer now.

## Why no exceptions

The verdict proposed to leave out the types of `val`s and type parameters. I measured each form on F#'s own source:

| rule | answers gained | share |
|---|---|---|
| the typed list of round 2 | 20,434 | 100% |
| **everything spelled (this one)** | **20,028** | **98.0%** |
| without the types of `val`s | 20,101 | 98.4% |
| also without type parameters | 20,113 | 98.4% |

None loses an answer of `main`'s. The 406 that the simple rule loses are mostly functions that share a name with a type: `string`
99, `uint16` 57, `int` 46, `byte` 41.

**Inference:** 367 more types in F#'s own source, in 38 files, and no file has fewer.

## How I know

- **Names in scope, by F#:** 507 combinations of a name's form and its place in a signature, and every signature of the grid. The
  rule misses none.
- **`signature_module_open_grid`** compares each use with F#. Where the program opens the module itself, every name that the
  signature doesn't spell has an answer, unless the kind brings in names that it doesn't declare. Compared with the typed list,
  453 more uses in each of the two big grids have no answer.
- **The wrong uses are `main`'s, and no others:** 82 and 98 (89 and 105 before), and 36 and 36 with a renamed `[<AutoOpen>]`. Any wrong
  use in another kind of declaration fails the test.
- **A property test** compares the barriers with a model that replays the opens, and each remembered answer with a fresh one.
- **Each part undone fails a test:** 11 of 11 from before, and 14 of 14 new ones.

**Not measured: Paket,** as I can't get its source here.

## Checks

All pass:

- **On the final code, one commit of `main` ago** (#2612, which doesn't touch `sema`): formatting, Clippy for the workspace and
  without features, strict rustdoc, all tests of `borzoi-oracle-harness`, `borzoi-sema`'s 384 library tests and 627 others
  (signatures, opens, contributors), and the sweep `infer-corpus-dump`. After the rebase, the new test and the grids again.
- **Before the last two rebases:** the whole sema suite (1,976 tests). Before the abbreviation went back to `main`'s rule also:
  the sweeps `silent-region`, `resolve-corpus`, `infer-corpus-diff`, `attr-resolution` and `infer-incremental`, and the gate's
  `resolution` step.

**Left to CI:** the LSP's tests, `borzoi-corpus-diff` and the rest of the gate.

## `type-extensions` (#2466)

Not started again, as you asked. `claude/plain-type-extensions-2466` at `693dc172c` is pushed as it is. It waits for your figure
from DiffSharp, whose source I can't reach. Measured so far: 92 more answers in the gate, 96 in F#'s own source.

## Texts for two issues

#2534 covers neither, and my rules don't let me open issues. `main` gives all these wrong answers too.

**1. sema: after an `open`, a name can mean the wrong thing where something inside the opened module opens itself**

A module or type with `[<AutoOpen>]` inside the opened module declares the name, and we say something that F# hides. `size` here
is `Lib.Nested.size`, and we say `Lib.size`:

```fsharp
module Lib                                     // Lib.fsi
val size: int
[<AutoOpen>]
module Nested =
    val size: int
```
```fsharp
module App                                     // App.fs
open Lib
let a = size
```

`signature_module_open_grid` pins them as `| wrong`: 82 and 98 uses, and 36 and 36 where the project has another name for
`[<AutoOpen>]`. Its `KNOWN_WRONG` lists the kinds: a value or a union case, and the name again as a value, an exception or a
static member in such a module or type.

**Done when** each gets F#'s answer, or none, and the grid's `KNOWN_WRONG` is empty.

**2. sema: an `open` misses a module that F# opens**

In each, `size` is the library's for F#, and we say the program's own:

- **A `private` module that opens itself,** used in its own namespace. `namespace Lib` with `[<AutoOpen>] module private Inner =
  let size = 1`, and in a later file `namespace Lib`, `module App =`, `let size = 0`, `open Lib`, `let a = size`.
- **An abbreviation of several modules.** With `module M` in one file, and a module `M` in `namespace Lib` in the next, a program in
  `namespace Lib` has `module P = M` and `open P`. F# opens both, and we open only the second.
- **A module two deep in modules that open themselves, in a signature.** `Lib.fsi` has `namespace Near.N`, with `[<AutoOpen>]
  module U`, in it `[<AutoOpen>] module P`, and in that `[<AutoOpen>] module N` with `val size: int`. Then `open N` in a later file
  of `namespace Near.N`. If the modules stand in an `.fs` alone, we give no answer.
- **A DLL's module at the root that opens itself,** with another module of its name in it: `open M` opens both, and we open the
  outer one.

`signature_open_chain_diff` shows all but the last, which it doesn't make.

**Done when** each gets F#'s answer, or none, and the generator makes the last too.
