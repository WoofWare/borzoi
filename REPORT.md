# Give no answer where an extension may decide between two types (#2498)

**The commit:** `4a4bc9c` on `claude/older-type-with-the-path-2498`, on top of `main` at 118bc97.

**The 5 wrong `HtmlDocument`s go, and 4 right answers go with them.** All 4 are `List.Empty` in two lines of FSharpLint, in a file that also opens `System.Collections.Generic`.

## PR text

TITLE: Give no answer where an extension may decide between two types (#2498)

```fsharp
open Older                  // has type D, and an extension member D.Parse
open Newer                  // has another type D
let a = D.Parse "x"         // F#: Older.D. We said Newer.D.
```

If libraries have two types of one name, F# tries those with the fewest type parameters first, and of those the newest first. It takes the first that has the next name of the path, and it may have that by an extension member.

We don't see which type an extension is of. So if some library has a static extension of the next name, we now give no answer where F# may take another type of the first name: one that it tries before the type we'd take, or any if that one doesn't have the next name itself. We never give the other type's answer instead.

**Over 26 projects, 5 wrong answers go, and 4 right ones go with them.** The 5 are `HtmlDocument`s in FSharp.Data's tests. The 4 are `List.Empty` in FSharpLint, in a file that also opens `System.Collections.Generic`.

**It doesn't cover** a type of the project against a library's type, or a path in a type or a pattern.

## Since the last version: rebased after #2559

- **It still applies.** #2559 asks whether a library has a path that the *project* has too. This is about two types of libraries.
- **The conflicts** were in `.gitignore`, `lookup.rs` and `common/mod.rs`. Both sides only add lines there, and the product code of this change is as it was.
- **The grid uses `common/answer_grade`'s grader now,** as the one of #2559 does: every answer in the probe file has to be F#'s declaration at its exact place. Before, it compared only whose type it is. It passed at once, and its manifest doesn't move.
- **New:** a test that no two cells are the same program, and the manifest's line in `.gitattributes`.
- **A gap in the tests, closed:** when I undid each part again on this base, no test in the groups that I ran caught two of ten. One is that only an extension of the *next name* counts. The other is the answer for assemblies that are built by hand in tests. `an_extension_of_the_next_name_alone_withholds_a_type_from_the_path` catches both now.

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

**It doesn't cover** a type of the project against a library's type, or a path in a type or a pattern.

## Checks

**On 0b2463e, with this content, everything passes and no manifest moves:**

| check | result |
|---|---|
| formatting, Clippy for the workspace, and for `borzoi-sema` without features | pass |
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| all eight steps of `project-corpus-gate.sh` | pass |
| all tests of `borzoi-sema` | 2,345 pass, none fails |
| all tests of `borzoi` | 2,125 pass, none fails |
| all tests of `borzoi-oracle-harness` | pass |
| the eight sweeps of `sema` and the five of `lsp` | pass |
| undoing ten parts, one at a time | a test fails each time |

Eight of the ten parts were undone on 0426843, before the last two rebases.

**After the last rebase, on 118bc97,** I ran again, all passing: formatting, Clippy, the groups of tests that this change moves, and the gate's steps `corpus-diff-tests`, `resolution` and `xml-doc-source`. They include #2578's comparison of whole lists of references.

**Not run:** the sweeps of the other crates, and codex. The cost over the 26 projects was measured on ba7d25d, and I didn't measure it again.
