# Report: #2254, an operator written right against the `..` of a range

**Commit `b27c95e`** on `claude/operators-against-ranges-2254`, one commit on
`origin/main` `780c355`. This is the answer to Codex's round 1 (on `e43d73aa5`).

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

## Round 1's findings

Both are fixed, by following F#'s rule and not by patching the loop. F# reads
the operand of an invalid operator as it does a valid one's, builds the same
node, reports FS1208, and reads on. Now we do too:
- `[yield 1.. @ -n]`: one error, and `-n` keeps its negation.
- `let x = [yield 1.. ++ x]` with an indented `let y = 1` below: `y` is kept.

My grid missed both because it compared two rejected files only outside the
damage. Now, where FS1208 is F#'s only error, ours must be the same errors in
the same places, with the same tree. Where F# has other errors too, we must keep
the same declarations. The two missing kinds you named are in the grid.

## How I know

- `parser_diff_range_operator_grid`: 35,912 sources against F#. 248 differ and
  are in its manifest, each in a way that we differ without a range too:
  - 130: an invalid operator is the operand of another one (`1..= @t`, like
    `1 = @t`; #1639, in `docs/fcs-divergences.md`).
  - 40: the FS1208 of `?t` starts at the `?` (the same document).
  - 25: a lone `~` (`[~t]`), and the offside declaration after it is lost.
  - 50: a broken operand (`[(f !)]`, `[[1, ]]`), and the same.
  - 3: `seq { 1 &! |t }`, which both reject.
- **70,000 random sources**, the same ones through `main` (`780c355`) and through
  this change, each compared with F#. These replace the 66 and 510 of my last
  report:

  | | sources |
  |---|---|
  | F# accepts: now right, `main` was wrong | 5,266 |
  | F# accepts: now wrong, `main` was right | 0 |
  | F# accepts: still wrong | 28 |
  | F# rejects: now agrees with F#, `main` didn't | 1,081 |
  | F# rejects: now recovers differently from F#, `main` agreed | 84 |
  | F# rejects: we now accept, `main` rejected | 30 |

  Each of the 30 holds a fault that `main` accepts without a range: `[- *]`,
  `[assert *]`, `[1 :?> int @ t]`, `(1 :?> (int) ..*x[1])`, or
  `for i in 1 -> 1 : int, 1`. I didn't look into each of the 84.
- **Each part undone on its own fails a test**: the infix continuation, the error
  recovered in place, stopping at a valid operator, what follows the operand,
  both checks for a closing bracket, and no FS1208 beside an operand's own error.
  When I first tried, no test failed for five of those seven, so I made the grid
  stricter and added a small test of our own tree and errors.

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
- The grid and the new small test: passed.

On the commit before it, whose parser is the same and which has 2,000 sources
fewer in the grid and not the small test:
- All `cst` tests: 5,793 passed, none failed.
- The `parser-corpus-diff` sweep: passed, and no manifest moves.

**Left to CI:** the other `cst` sweeps, and everything that depends on `cst`.
