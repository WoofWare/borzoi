# Decline a project's module where a library's came into scope later (#2476)

**The commit:** `c312559` on `claude/library-module-opened-later-2476`, on top of `main` at d722e38.

**All 8 wrong answers in FsCheck's tests go, and not one right answer goes with them**, on the 23 projects, FsToolkit.ErrorHandling, and the tests of FSharp.Data and FsCheck.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

- **F#'s rule:** it tries the modules of a name in the order that they came into scope, newest first, and takes the first that has the next name.
- **We looked in the project first, whatever the order.** Now, where we find the name in the project's module, we ask whether a library's module of that name came into scope later and may have the next name. If so, we give no answer.
- **What counts as later:** an `open` written after the one that brought the project's module, or after the module itself if it's in the same file. A module from an earlier file is older than every `open`. One at the root is older than the enclosing namespace too.
- **The library's `[<AutoOpen>]` modules** in an opened namespace count as well.

**Only answers are taken away.** We never give the library's.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| the 23 projects | 254,963 → 254,963 | 42 → 42 | 266,852 → 266,852 |
| FsToolkit.ErrorHandling | 9,641 → 9,641 | 93 → 93 | 11,030 → 11,030 |
| FSharp.Data.Core.Tests | 18,955 → 18,955 | 109 → 109 | 4,453 → 4,453 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 5 | 3,873 → 3,881 |

By name only, with the study's harness on `main` at 8b51c73, with and without the fix. The 5 left in FsCheck's tests are #999.

## The grids

- **New, `project_and_library_module_grid`:** 1,190 paths against F#. It crosses where the project declares its module (7 places), where the library does (5), what the library's has of the next name (a value, a class, a union case or a module), whose `open` is last, which of the two has the next name, and whether the path goes on. Before the fix we took the project's module wrongly in 48. Now in none.
- **16 right answers in the grid are lost.** In all of them the library's `Leaf` is itself a module and the path ends there, so F# passes it over and takes the project's. We could tell that apart, but no project had it.
- **27 cells are wrong the other way round, and stay:** the project's module is in an `[<AutoOpen>]` module of its own, and we take the library's. That's #2473, `main` does the same, and each line says so.
- **What Codex asked of #2475's grid is in this one too:** it starts with `unmodelled_project_binder_failures`, which finds nothing, and it asks for `Leaf` and for the module at their own names.
- **`dotted_head_order_grid` had this shape already,** pinned as wrong under #1355 and #1778. 8 of those lines now have no answer. No #1355 line is left in that grid.

**It doesn't cover:** a path in a pattern or a type, and types of the project against a library's module (#1778).

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,315 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass, and no manifest moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of its manifest moves |
| the pinned metric names of `borzoi-corpus-diff` | passes, with 14 new names for the new cause |
| undoing 9 parts, one at a time | a test fails each time |

These ran on `main` at ce1e07c. Since then I rebased and changed the new grid's test, and nothing else. After that I ran that grid, `dotted_head_order_grid`, `opened_module_head_grid`, formatting and Clippy on `borzoi-sema` again: all pass.

**`unread_reference_table` moves by 4 lines:** a module in the same file, above an `open` of an assembly with the same module, now gets no answer.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, a subagent and codex.
