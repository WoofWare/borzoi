# Report: #2254, an operator written right against the `..` of a range

**Commit `afae733`** on `claude/operators-against-ranges-2254`, one commit on
`origin/main` `870379e`. This is the answer to Codex's round 2 (on `5575993dc`).

**It conflicts with `claude/backtick-attribute-panic-2231`** in one place: the
`use classify::{…}` list in `parser/mod.rs`. Keep both edits: this branch adds
`op_text_starts_minus_expr`, and that one removes `raw_trivia_kind`.

## What was wrong, and the rule

`1..` is one token (`int '.' '.'` in `lex.fsl`), so in `[1..=10]` the operator
is `=`. In `pars.fsy`, `declExpr DOT_DOT` is a whole `declExpr`, so an infix
operator after an open range takes the range as its left operand: `[1..=10]` is
`(1..) = 10`. We rejected every infix operator, `::` and cast there.

Operators that F#'s `minusExpr` takes before an operand (`+`, `-`, `%`, `@`, `^`
and longer ones of those classes) start the upper bound instead.

## Round 2's findings

1. **The place of the error.** When an operand is missing before a `)` or `}` that
   the lex filter dropped, the error now stands at that bracket, and the check for a
   keyword doesn't look past it. I fixed it where every such error is made, so
   `(1 + -)`, `(1, &)`, `(_.)` and `(upcast)` no longer damage the next declaration
   either, as they do on `main`.
2. **The small test** now asserts the one error and its place, in five sources.

**Your property is in the grid**, for all its sources: no error of ours starts in a
later declaration unless F# has one there. 131 sources still break it, and they are
the same 131 as on `main`: an indented `let` after a binding that fails.

Round 1's two findings are still fixed: F# reads the operand of an invalid operator
as it does a valid one's, builds the same node, reports FS1208 and reads on, and
now we do too.

## How I know

- `parser_diff_range_operator_grid`: 40,816 sources against F#, now also in
  parentheses and with nothing around the range. 399 differ. I ran the same grid
  over `main`'s parser: 15,889 differ there, and **none of the 399 is worse than on
  `main`** in the verdict, the tree, the declarations or the place of an error.
- **70,000 random sources**, the same ones through `main` (`70531a8`) and through
  this change, each compared with F#:

  | | sources |
  |---|---|
  | F# accepts: now right, `main` was wrong | 5,266 |
  | F# accepts: now wrong, `main` was right | 0 |
  | F# accepts: still wrong | 28 |
  | F# rejects: now agrees with F#, `main` didn't | 1,081 |
  | F# rejects: now recovers differently from F#, `main` agreed | 100 |
  | F# rejects: we now accept, `main` rejected | 30 |
  | an error in the later declaration: `main` / now | 894 / 826 |

  The 100 were 84 before this round. I looked at 8 of the new ones, and in all of
  them our tree is `main`'s: we keep the next `let`, where F# loses it. The
  comparison only sees that now that our error no longer stands on that `let`.

  **The 30 newly accepted**: in each I found a fault that `main` accepts in a
  smaller file with no operator after a `..`: a prefix operator, `assert` or
  `downcast` before a bare `*` (`[- *]`); an invalid operator after a type
  (`[1 :?> int @ t]`); `for i in 1 -> 1 : int, 1`; or `(1 :?> (int) ..*x[1])`. None
  is new by this change alone: they were rejected only for the range before them.
- **Each part undone on its own fails a test**, the two of this round included.

## What the subagent found

That was on my first version, and its one real defect is fixed. No subagent has
seen the new code for invalid operators.

## Issue to file: an infix operator before a range that starts with `..`

My brief says not to open issues, so here is the text.

> **cst: `..3` is rejected as the right operand of an infix operator**
>
> F# accepts each of these, and we report "expected `]` to close the list
> expression":
>
>     let x = [s = ..3]
>     let x = [1 + ..3]
>     let x = [s && ..3]
>     let x = [1 :: ..3]
>     let x = a.[s = ..3]
>     let x = [1..= ..3]
>
> In `pars.fsy`, `DOT_DOT declExpr` is a `declExpr`, so it can be the right
> operand of any infix operator. We take it after a comma, after `:=` and as an
> argument (`[1, ..3]`, `[s := ..3]`, `[f ..3]`). After a prefix operator
> (`[- ..3]`) F# rejects it too, since that takes a `minusExpr`.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The range, prefix operator and `fsyacc` tests: 318 passed. After that I only
  added one small test, which passes.

On the same change one base earlier (`70531a8`):
- All `cst` tests: 5,798 passed, none failed.
- The `parser-corpus-diff` sweep: passed, and no manifest moves.

**Left to CI:** the other `cst` sweeps, and everything that depends on `cst`.

## PR text

TITLE: Read an operator written against the `..` of a range (#2254)

F# reads `1..` as one token, so in `[1..=10]` the operator is `=`. An open range is
a whole expression to its grammar, so that is `(1..) = 10`, and `[1..<m>10]` is
`((1..) < m) > 10`. We rejected both, as we did any infix operator, `::` or cast
after an open range. Now the operator takes the open range as its left operand.

Operators that F# takes before an operand (`-`, `+`, `%`, `@`, `^` and longer ones)
start the upper bound instead. If one isn't a valid prefix operator (`1..++x`), we
now report FS1208 and read on, with F#'s tree.

An operand that is missing before a `)` is now reported at the `)`. The error used to
stand at the token after it, often the next declaration's.

How it was checked:
- 40,816 generated sources against F#: 15,889 differed before, and 399 do now, none
  of them worse than before. The manifest lists them.
- 70,000 random sources against F#. Of those that F# accepts, 5,266 are newly right
  and none is newly wrong. Of those that F# rejects, 1,081 newly agree with F#, and
  100 newly recover in another way.
- 30 of the random sources that F# rejects are newly accepted. Each has a fault that
  `main` accepts in a smaller file too: `[- *]`, `[1 :?> int @ t]`,
  `for i in 1 -> 1 : int, 1` or `(1 :?> (int) ..*x[1])`.

Not covered: an infix operator before a range that starts with `..` (`[1..= ..3]`),
which we also reject without the first `..` (`[s = ..3]`).
