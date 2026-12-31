# Decline a project's module where a library's is in scope too (#2476)

**The commit:** `3b54084` on `claude/library-module-opened-later-2476`, on top of `main` at ba7d25d.

**All 8 wrong answers in FsCheck's tests go, and not one right answer goes with them**, on the 23 projects, FsToolkit.ErrorHandling, and the tests of FSharp.Data and FsCheck. This is the rule without the order, as you suggested after Codex's round 1.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

- **F#'s rule:** it tries the modules of a name in the order that they came into scope, newest first, and takes the first that has the next name.
- **We looked in the project first, whatever the order.** Now we give no answer if a library's module of that name is in reach and may have the next name.
- **In reach** means by any `open` in scope, before or after, by the enclosing namespace, or in an `[<AutoOpen>]` module of one of those. We look at the name as written, so an alias of the project's module is covered too.
- **Two are left out,** since F# has them in scope before anything of the project's: a library's module at the root, and FSharp.Core's own, unless the file opens them.
- **A path that starts with `global.` keeps its answer.**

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

**`project_and_library_module_grid`** is new: 1,870 paths against F#.

| in the grid | wrong | right answers lost against `main` |
|---|---|---|
| `main` | 72 | |
| the version that Codex reviewed, with the order | 12, all with an alias above the `open` | 44 |
| **this one** | **0** | 120 |

- **It crosses** where the project declares its module (11 places), where the library does (5), what the library's has of the next name (4 kinds), whose `open` is last, which of the two has the next name, and whether the path goes on.
- **New in it:** an alias above and below the `open`s, an earlier block of the same namespace, and `global.`.
- **What Codex asked of #2475's grid is in this one too:** it starts with `unmodelled_project_binder_failures`, which finds nothing, and it asks for `Leaf` and for the module at their own names.
- **Some cells are wrong the other way round, and stay:** the project's module is in an `[<AutoOpen>]` module of its own, and we take the library's. That's #2473, `main` does the same, and each line says so.

**`dotted_head_order_grid`** had this shape already, pinned as wrong under #1355 and #1778. 8 of those lines now have no answer, and 12 lines lose a right one.

**`opened_module_head_grid`**, #1996's grid: the 3 lines that it pinned as wrong under `alias-then-open` now have no answer, and 5 lines lose a right one. I took the excuse for those 3 out of the test.

**Three tests in `resolve_signature_exports` move.** The project and a library both have `ProbeNs.Shared`, and the file is inside `ProbeNs`. F# takes the project's there, and we now give no answer. The tests pin that, and check too that we still find the project's module without the library. If you'd rather keep these, "a library's half of the very namespace that holds the project's module doesn't count" would do it. I left it out, since it's about the order again.

**`unread_reference_table`** moves by 6 lines, all to no answer. In 2 of them the file's own module stands below the `open`, so `main` was right.

**It doesn't cover** a path in a pattern or a type, or types of the project against a library's module (#1778).

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,311 pass. 5 failed, all explained above, and those pass now |
| the 5 sema sweeps that have a manifest | all pass, and no manifest moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of its manifest moves |
| the pinned metric names of `borzoi-corpus-diff` | passes, with 14 new names for the new cause |
| undoing 8 parts, one at a time | a test fails each time |

The full tests, the sweeps, the gate and the undo checks ran on `main` at d722e38. After them I changed only those five tests and an unused name in the code, and rebased. Then I ran again, all passing: the whole Clippy, formatting, the 377 unit tests of `borzoi-sema`, and 150 of its other tests, with all the grids and signature tests that moved.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, a subagent and codex.
