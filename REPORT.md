# Name a library's module only where it has the rest of the path (#2475)

**The commit:** `058618c` on `claude/type-before-its-module-2475`, on top of `main` at d722e38.

## Since Codex's round 1

1. **A position that gives up now stops the whole path.** The finding was right: we gave 16 wrong answers in the new table that `main` doesn't give. `main` gave 22 others there, and those go too: 16 where the shorter position is an alias beside a module, and 6 where the path ends at the other library's module, and F# takes an extension on the type. I asked the same question of the other early returns: every one of them ends at this one place, so one rule covers them, whether the other position is longer or shorter.
2. **The grid now asks for `Leaf` at its own name too.** 9 of the 1,056 lines turn from "no answer" into an answer, all 9 right.
3. **The failures start with `unmodelled_project_binder_failures`.** It finds nothing.
4. **The second library** is a table of its own, `library_type_and_module_rooting_grid`: 1,800 paths, with the references in both orders. Against `main`, 72 lines there lose a right answer that was the other library's, and 16 one that was the module's.

**The 84 wrong answers of #2475: 77 go, 2 were gone already, and 5 stay for another reason.** 7 more go in FsToolkit.ErrorHandling. The cost is 23 right answers, all in FSharp.Data's tests, and none on the 23 projects.

## What was wrong, and what we do now

```fsharp
open L                      // a library with type D, module D, and an extension member `D.Parse`
let a = D.Parse "x"         // D is the type. We said the module.
```

- **The cause:** where we found the next name neither in the module nor in the type, we kept the module for the first name. F# takes a module only if it has the rest of the path.
- **Now we name nothing there.** The same goes for a path that ends at something in the module that is no value, such as another module.
- **#2206 goes away too**, as you hoped. A path that goes on past a module's generic type (`Parser.State.Length`) gets no answer, and neither does one that ends at a static class.
- **If the path writes the namespace** (`L.D.Parse`), F# looks at the type first, extension members included. We don't know what an extension extends, so we give no answer if any library has an extension member of that name.

**Only answers are taken away.** In every grid that moved, and in all 26 projects, every change is from a name to no name. After the rework I measured the projects again: the figures below are the same.

**I didn't need the facts from #2478.** That change asks whether some module may take a path from a type. Here we've already read the module, and know what it has.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| the 23 projects | 254,963 → 254,963 | 42 → 42 | 266,852 → 266,852 |
| FsToolkit.ErrorHandling | 9,641 → 9,641 | 93 → 86 | 11,030 → 11,037 |
| FSharp.Data.Core.Tests | 18,955 → 18,932 | 109 → 32 | 4,453 → 4,553 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 13 | 3,873 → 3,873 |

By name only, with the study's harness on `main` at 8b51c73, with and without the fix. Of the 32 left in FSharp.Data's tests, 27 are the debatable `row?Name`.

- **The 23 right ones** are `Prop.forAll` (15), `Gen.oneof` (4), `Gen.sized` (2), `Gen.elements` and `HtmlRuntime.getTables`: only the first name of each. The module does have the next name, but we don't see it. FsCheck 2 compiles several F# functions to one .NET name, and we then don't know their F# names. The last is internal, and seen through `InternalsVisibleTo`.
- **5 `HtmlDocument`s stay wrong**, for a third reason. A type opened later has the name but not `Parse`, and an older type has it, by an extension. We take the later type. I left it: it's about two types, not a type and a module.

## The grids

- **New, `library_type_and_module_grid`:** 1,056 paths against F#. It crosses where the library declares the type and the module (4 places each: two opened namespaces, an `[<AutoOpen>]` module, the enclosing namespace), what the type has of the next name (5 ways), what the module has (7), and the shape of the path (3). Before the fix it had 259 wrong first names and 71 wrong second ones. In the grid the fix costs 3 right first names and 1 second one, all with the namespace written.
- **It has none left where we take the module wrongly.** 141 first names and 70 second ones are still wrong the other way round: we take a later type, and F# an older module. That's #2109, and each line says so.
- **`companion_head_diff` had 52 of these pinned as wrong,** and they are gone. All 24 of the kind "the head doesn't count an extension on the type" went, so I took that kind out. The 64 right answers that it loses all have the namespace written, beside an extension member of that name on some other type.
- **`assembly_container_precedence_grid`:** 6 lines, where we named something on a line that F# rejects.

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,317 pass, none fails |
| the sema sweeps that have a manifest | all 5 pass, and no manifest moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of the manifest moves |
| undoing 12 parts, one at a time | a test fails each time |

These ran on `main` at 272198a. Clippy then found one type in the new test too complex, so I gave it a name, and rebased. After that I ran the new grids, formatting and the whole Clippy again: all pass.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, a subagent and codex.

## Follow-ups

**Two types of one name** (the 5 `HtmlDocument`s). F# takes the older type, whose extension member has the next name. We take the newer.

```fsharp
// L.fs, the library
namespace Older
type D = { X: int }
[<AutoOpen>]
module Ext =
    type D with static member Parse (s: string) = { X = s.Length }
namespace Newer
type D () = class end

// A.fs, the program
module A
open Older
open Newer
let a = D.Parse "x"         // F#: `D` is Older.D. We say Newer.D, and nothing for `Parse`.
```

**Several F# functions with one compiled name** is #2171.
