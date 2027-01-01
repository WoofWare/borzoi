# Report: anonymous copy-and-update

Branch `claude/parser-shapes-from-real-code-anonymous-copy-and-update`: one commit, **`c8a9341`**, on `origin/main` at `6688e48`. It replaces `cc33ca5`.

`{| f 1 with Age = 41 |}` now gets F#'s tree. So does `{| (+) = b |}`: **#1861 is done**.

## Read first: the reverse check isn't empty

You asked for an empty list, `(or)` and inline IL aside. I ran the reviewer's sources again, 583,826 of them, and **673 others go from rejected to wrongly accepted**. None is wrong because of an anonymous record. Each has a mistake elsewhere that `main` also accepts, and `main` rejected the file only because it couldn't read the record. I traced each to its cause on `main`:

| Sources | The mistake, which `main` accepts too |
|---|---|
| 535 | An indented first expression after `module M`, or `[<Literal>] let x = …` on one line there. `main` accepts both with a plain `q` in place of the record. |
| 138 | Nearly all: ordinary braces beside or inside the record, such as `{ ?x = 1 }`, `{ _.F = 1 }`, or `{ f` with its `with` further left. Two are a list comprehension and a `match`, each with a line too far left. |

The other 71 are 47 with `(or)` and 24 with inline IL. No valid source got worse.

## #1861 is settled: please close it when this has merged

F# takes `(+)`, `(*)`, `M.(+)`, `(|A|_|)` and `base.X` **only as the first field**, the rule that #1055 found for ordinary braces. We now give F#'s answer for all five in every position:

| Position | F#, and we |
|---|---|
| First, alone or with more fields after it | accept, with the same tree |
| Later, after a `;` or on a line of its own | reject |
| After a `with`, first or later, on its line or on the next | reject |
| With no value, or with no `=` | reject |

The branch's grid has all five as the first field, but only `(+)` in the other positions. So I ran the rest separately, in `{| … |}` and `struct {| … |}`: the five, and 26 other names near them, 697 sources in all. I didn't add them to the grid, as the pull request is being opened.

For the five there is no difference. Among the other names there are two, each on `main` somewhere too: `(or)`, which we accept and F# rejects (`docs/fcs-divergences.md`), and `(<@ @>)`, which the quotation branch fixes. A spaced `( * )` is an error for both.

## What changed after Codex round 2

1. **Ordinary braces are read exactly as on `main`**, for `_.F` and `?x` as well. So valid code such as `{ _.F with A = 1 }` is an error again, as on `main`, and `brace_field_equals_grid.txt` no longer moves.
2. **FS0609 only when the record has no other error.** The grid compares its place only where F# reports nothing else. `docs/fcs-divergences.md` says so.

## What it does

F# reads the start of `{| … |}` as an application, then `with` or `=`. We took only a name. We now read the application, so `(f 1)`, `!r`, `_.F` and `?x` can be the source.

- Without a `with`, `{| f 1 |}` is an error over `f 1`, and `copy_source()` returns the `f 1`, unless an `=` follows.
- Where a line to the left ends the `with`'s block before the `|}`, the `|}` is an error, as in F#. `main` accepts that with a plain name.

## The manifest that moves

`parser_corpus_diff.txt`: four of F#'s own broken test files (`AnonymousRecords-01.fs`, `Record - Anon 04.fs`, `05` and `06`) go from `outside-damage` to `exact`. Our whole recovered tree is now F#'s, because `copy_source()` shows the application.

## How I know

In `parser_diff_anon_recd`, F# decides each cell:

- 59 kinds of head, 22 continuations and 4 kinds of braces: 5,192 cells. With the parser's change undone, 1,180 failed (measured before round 1).
- 15 bodies with their lines moved to every column, in 15 kinds of surroundings.
- Nine bodies for `copy_source()`.

## The independent review

A fresh subagent graded about 583,000 sources before round 2, and ran no command that needs a prompt. It found no valid record that the change breaks. `new T struct {| A = 1 |}` is still rejected, as on `main`.

**Broken code.** `[<A({| r + 1 |})>]` and then `let x = 1` loses the `x`, which `main` keeps; `main` loses it for `{| f |> g |}`. `{ {| 1 }` loses the next `let` too; `main` loses it for `{ {| f }`. The other way, `[<A({| 1 |})>]` now keeps it. An unclosed `{| f 1 with A =` loses the declarations after it, as `{| r with A =` does on `main`.

## Checks

On this very commit, all passed: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features, and on `borzoi-cst`'s library alone; its docs with warnings as errors; all of `cargo test -p borzoi-cst` (1,380 unit and 4,385 integration tests); the harness's `hostile::` tests; and the sweeps `parser-corpus-diff` and `recovery`.

**Left to CI:** the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate. `borzoi-sema` resolves `copy_source()`, so it now also sees the names in `{| f 1 |}`.

The issue on ordinary braces is filed as #2555.

## PR text

`{| f 1 with Age = 41 |}` is valid, and we reported an error, because we took only a name before the `with`. F# reads an application there, and we now do too: `{| (f 1) with … |}`, `{| !r with … |}` and `{| (+) = b |}` (#1861) are read as F# reads them.

Without a `with`, `{| f 1 |}` is an error. It's now reported over `f 1`, and the typed tree keeps the `f 1` as the record's source. A `with` whose block ends before the `|}` is an error, too.

Ordinary braces are read as before.

Tested against F# with two grids, one of every kind of expression before a `with`, an `=` or nothing, and one that moves the lines of a record to every column.
