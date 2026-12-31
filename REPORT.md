# Report: #2254, an operator written right against the `..` of a range

**Commit `7a41029`** on `claude/operators-against-ranges-2254`, one commit on
`origin/main` `6aaa6c4`.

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
- None of the 22,626 differs, so the grid has no manifest. An earlier version had
  one of 567 lines, all #1639. The fix for #1639 landed meanwhile, and every
  line went.
- Before my change, 1,224 of the 4,104 sources that I tried first were wrongly
  rejected.
- Each part undone on its own, on this commit: without the infix continuation,
  6,315 sources of the new grid and 339 of the 1,170 in the older one differ from
  F#. Without the report of an invalid prefix operator, 610 and 16 do.
- The new branch in `continue_range_expr` checks for a closing bracket twice.
  Without both checks, `diff_ast_range_open_upper_in_paren` fails. Without the
  outer one alone, nothing does: the inner one covers it.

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

On `main` at `6aaa6c4`, which has the fix for #1639. That fix touches the same
code, so I ran everything in `cst` again:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- All `cst` tests: 5,755 passed, none failed.
- The `parser-corpus-diff` sweep: passed, and no manifest moves.

On the first version, based on `9dddaa8`: Clippy on the workspace, Clippy on
`cst` without features, and both documentation builds passed. The subagent's
work was on that base too.

**One run over all four of my branches, merged locally** (never pushed), on the
old base:
- Tests of everything that depends on `cst` (`print`, `sema`, the server and the
  rest): all passed but one, `steps_grow_with_the_errors_not_their_square` in
  the server. #2231 caused it, and it's fixed there.
- The `cst` sweeps: all passed but `parser-corpus-diff`, where three lines moved.
  They are #2231's too, and explained in its report.
- The sweep of `print` and the first six of `sema` passed. Then the run hit its
  time limit, inside `infer-incremental`.
- **Left to CI:** `infer-incremental` and the `sema` sweeps after it, the
  server's sweeps, and `project-corpus-gate.sh`.
