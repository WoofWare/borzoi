# Report: #2254, an operator written right against the `..` of a range

**Commit `ac912aa`** on `claude/operators-against-ranges-2254`, one commit on
`origin/main` `066dfe0`.

**It conflicts with `claude/backtick-attribute-panic-2231`** in one place: the
`use classify::{…}` list in `parser/mod.rs`. Keep both edits: this branch adds
`op_text_starts_minus_expr`, and that one removes `raw_trivia_kind`.

## What was wrong, and the rule

The lexer was right already. `1..` is one token (`int '.' '.'` in `lex.fsl`),
so in `[1..=10]` the operator is `=`. The parser was wrong: in `pars.fsy`,
`declExpr DOT_DOT` is a whole `declExpr`, so an infix operator after an open
range takes the range as its left operand. `[1..=10]` is `(1..) = 10`, and
`[1..<m>10]` is `((1..) < m) > 10`. We rejected every infix operator, `::` and
cast there, with or without spaces.

The other half of the rule: operators that F#'s `minusExpr` takes before an
operand (`+`, `-`, `%`, `@`, `^` and longer ones of those classes) start the
upper bound. We now report an invalid one there (`1..++x`).

## What it doesn't claim

- **#1639** is untouched: we still don't report FS1208 for an invalid `!` or
  `~` operator (`1..~+x`). Every line of the new manifest is one of those.
- **An infix operator before a range that starts with `..`** (`[1..= ..3]`,
  `[1..<m> .. 3]`) is still rejected, and F# accepts it. It has nothing to do
  with open ranges: `[s = ..3]` fails on `main` too. Worth an issue.

## How I know

- `parser_diff_range_operator_grid` (new): every run of one or two operator
  characters after `1..`, `s..` and `1.. ..`, in a list, an array, a `seq`, a
  slice and a `yield`; every run of three in all three shapes, with the
  contexts taken in turn. 22,626 sources, each compared with F# on the verdict,
  the tree where both accept, and the declarations left where both reject.
- `parser_diff_dot_dot_grid`: 39 new shapes (chains, casts, missing operands,
  `:=`, `<-`, a comma) and four new contexts (`yield`, `return`, `fixed`,
  `let … in`).
- On `main`, 1,224 of the first 4,104 cells were wrongly rejected. Now none is.
- Each part undone on its own: without the infix continuation, those 1,224 come
  back; without the report of an invalid prefix operator, 21 cells of one grid
  and 387 manifest lines of the other move.

## What the subagent found

It ran about 69,000 random sources and 440 by hand, against F# and against
`main`'s behaviour. It found one real defect in my first version: I left an
invalid prefix operator for the enclosing recovery, and after `yield`,
`return`, `fixed` or `let … in` an outer operator loop took it, so we accepted
`[yield 1..=2..@t]`. That is fixed, and those contexts are now in both grids.
It found no source that `main` gets right and the change gets wrong, no panic,
and no slowness (`1..=` 32,000 times takes 0.38 s in a debug build).

About 66 random sources that both sides reject now recover differently from
F# where `main` agreed, and about 510 improved.

It also noted these, all on `main` and none of them about ranges:
- We accept, F# rejects: `(% *)`, `^ * ..`, `1:?>a -> b(1)`, `assert- 1`,
  `1..let q = 1 in 1`.
- We reject, F# accepts: `1:>1..`, `let q = 1 in 1:1+1`, `list<int>..=`,
  `2.0<1>>1`.

## Checks

On the newest `main` (`066dfe0`):
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The two range grids and the new `fsyacc_*` tests: still running when I wrote this. I'll change this
  report if one fails.

On the commit before I rebased it from `9dddaa8` (the rebase was clean, and none
of the five new commits on `main` touches the parser itself):
- All `cst` tests: 5,738 passed, none failed.
- Clippy on the workspace, Clippy on `cst` without features, and both
  documentation builds passed.

**One run over all four of my branches, merged locally** (never pushed), on the
old base:
- Tests of everything that depends on `cst` (`print`, `sema`, the server and the
  rest): all passed but one, `steps_grow_with_the_errors_not_their_square` in
  the server. #2231 caused it, and it's fixed there.
- The `cst` sweeps: all passed but `parser-corpus-diff`, where three lines moved.
  They are #2231's too, and explained in its report.
- The sweeps of `print`, `sema` and the server were still running when I wrote
  this, with `project-corpus-gate.sh` after them. **Left to CI.** If they find
  something, I'll push the fix and change this report.
