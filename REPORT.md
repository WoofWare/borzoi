# Give no answer where an extension may decide between two types (#2498)

**The commit:** `7046b3e` on `claude/older-type-with-the-path-2498`, on top of `main` at ee4d067.

**The 5 wrong `HtmlDocument`s go, and 4 right answers go with them.** All 4 are `List.Empty` in two lines of FSharpLint, in a file that also opens `System.Collections.Generic`.

## What was wrong, and what we do now

```fsharp
open Older                  // has type D, and an extension member D.Parse
open Newer                  // has another type D
let a = D.Parse "x"         // F#: Older.D. We said Newer.D.
```

- **F#'s rule** (`CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities`): of the types of a name, it tries those with the fewest type parameters first, and of those the newest first. It takes the first that has the next name. Extension members count.
- **We don't see which type an extension is of.** So if some library has a static extension of the next name, we give no answer where F# may take another type of the first name.
- **Which others count:** where the type that we'd take has the next name itself, only those that F# tries before it. Where it hasn't, all of them.
- **A module's answer stays.** F# tries modules before types, so no type can take the path from one.

**The other way round was wrong too:** if the newer type has the extension, we took the older type's own member. The grid found that. No project has it.

**Only answers are taken away.** We never give the other type.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| the 23 projects | 254,963 → 254,959 | 42 → 42 | 266,852 → 266,856 |
| FsToolkit.ErrorHandling | 9,641 → 9,641 | 93 → 93 | 11,030 → 11,030 |
| FSharp.Data.Core.Tests | 18,955 → 18,955 | 109 → 104 | 4,453 → 4,458 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 13 | 3,873 → 3,873 |

By name only, with the study's harness on `main` at ba7d25d, with and without the fix.

**Three simpler rules cost more, and I dropped them:**

| rule | right answers lost |
|---|---|
| stop at any type that lacks the name, if some extension has it | 64: `Array.zeroCreate` with `open System`, and the like |
| count every other type, always | 46: also `HtmlDocument.Create` |
| go by newest first alone, not by type parameters | 4 here, and 7 in the corpus and the gate: `ImmutableArray.Create`, beside `ImmutableArray<'T>` |

## The grids

- **New, `two_library_types_grid`:** 828 paths against F#. It crosses where the library declares the two types (4 places), what each has of the next name (6 kinds), which of them is generic, and whether the path goes on. Before the fix, 90 first names and 42 second ones were wrong. Now none is. It costs 96 right first names and 36 second ones there, since every cell's `Leaf` is an extension's name somewhere.
- **`namespace_fold_matrix`:** one line, `NsDup.FromA`, is a known gap now. That test's environment has an auto-open that can't be resolved, so any extension may be there.
- **`companion_head_diff`:** 48 lines lose a right answer. A newer type of the name lacks the leaf, an older one has it, and the library has an extension of that name.

**It conflicts with #2476** in `lookup.rs` and `common/mod.rs`: both only add code there, side by side.

**It doesn't cover** a type of the project against a library's type, or a path in a type or a pattern.

## Checks

| check | result |
|---|---|
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,319 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass, and no manifest moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of its manifest moves |
| undoing 9 parts, one at a time | a test fails each time |

The full tests and the undo checks ran on `main` at 648a77b. After the last rebase I ran again, all passing: the whole Clippy, formatting, every group of tests that this change moves, the five sweeps and the gate's step.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, a subagent and codex.
