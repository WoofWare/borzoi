# Report: `Some 64<bit>` as a pattern

**Commit `c4f789a`** on `claude/number-with-measure-pattern`, one commit on
`origin/main` `066dfe0`.

## What was wrong

`LongIdentPat::view()` lists the kinds of child that such a pattern can have,
and it left out `MeasureLitPat`, the node for a number with a measure. So in a
debug build the check on the views panicked, and in a release build the view
refused the whole pattern. Sema then had no name for an extension member such as
`member x.F 1<m> = …`.

## What it does now

- The view lists the node, and sema reads past it as it does any argument.
- **So that it can't happen again:** if a view lists one kind of pattern (or of
  any such enum), the generator now makes it say of every other kind whether it
  can be a child. Forgetting one fails astgen's tests.
- **One more mistake, found by the grid:** F# reads a byte character (`'a'B`) as
  a number, so `'a'B<m>` is one constant. We rejected it, in patterns and in
  expressions.

## How I know

- `parser_diff_pattern_constant_grid` (new): 40 constants (each kind in F#'s
  `rawConstant`, `true`, `null`, `()`, and signed ones), with 10 forms of
  measure or none, in 46 places in patterns and 3 expressions: 21,560 files,
  each compared with F# on the verdict and the tree. None differs, so there's no
  manifest. On `main`, 4,060 panicked and 315 were wrongly rejected.
- Undoing the view's change brings the 4,060 back.

## What the subagent found

It compared 135,519 sources with F#, 80,000 of them random nested patterns. No
panic, and no other child that a view leaves out. In about 44,000 patterns, none
of the kinds that the table says are never a child was one.
- It noticed that my first version had no expression in its grid, though the
  commit said so. They are there now.
- **`'a'B<m>>x` is now rejected, and F# accepts it.** `main` accepted it with the
  wrong tree. `1uy<m>>x` and `f<int>>x` are rejected on `main` too: we don't
  handle a `>>` that closes a bracket and leaves a `>`. Worth an issue.
- At F# 4.6 to 5.0, `'a'B<m⏎    >` with the `>` further left is wrongly
  accepted, as `1<m⏎    >` already is.

It also found these on `main`, none about measures or views:
- We reject, F# accepts: `let (struct (1 as x, y)) = 1`,
  `member x.M (a = 1; b = 2) = 1`, `member _.M [P[]] = 1`.
- Another tree: `let 1 & 2 & x = 1` (F# has one flat `Ands`),
  `function 1 & x : int -> …`, `fun (C<'t>) 1 -> 1`, `x<m>:>obj`.
- We accept, F# rejects: `f x!x` (FS1141, #1059), `#r 1uy`.

## Checks

On the newest `main` (`066dfe0`):
- `cargo fmt --check`, and Clippy on `cst`, `astgen`, `sema` and `corpus-diff`: passed.
- The new grid, `child_views` and the new `fsyacc_*` tests: still running
  when I wrote this. I'll change this report if one fails.

On the commit before I rebased it from `9dddaa8` (the rebase was clean, and none
of the five new commits on `main` touches the parser itself):
- All `cst` tests: 5,738 passed, none failed. All of `astgen`'s: 53 passed.
- Clippy on the workspace, Clippy on `cst` and `sema` without features, and the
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
