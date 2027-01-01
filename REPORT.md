# Report: `Some 64<bit>` as a pattern

**Commit `f86c77e`** on `claude/number-with-measure-pattern`, one commit on
`origin/main` `6aaa6c4`.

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
- `'a'B<m>>x` and `1uy<m>>x`: these were wrong here, but **they are right now that
  #2546 is on `main`**. I merged this branch with `main` at `870379e` and compared
  nine such files with F#: the verdicts and the trees are equal.
- At F# 4.6 to 5.0, `'a'B<m⏎    >` with the `>` further left is wrongly
  accepted, as `1<m⏎    >` already is.

It also found some gaps on `main` that have nothing to do with measures or views.
I checked them again at `870379e`, and found no issue for them. My brief says not to
open issues, so here are the texts.

> **cst: three patterns that F# accepts are rejected**
>
> Each of these is valid F#, and we report an error:
>
> 1. `as` in a struct tuple: `let (struct (a as x, y)) = z`, and
>    `match z with struct (1 as x, y) -> 1`. Without `struct` we accept it.
> 2. A named field in a member's argument: `member x.M (a = 1) = 1` and
>    `member x.M (a = 1; b = 2) = 1`. In `let f (a = 1; b = 2) = 1` we accept it.
> 3. A case with an empty list right after it, in a member's argument:
>    `member _.M [P[]] = 1`. In `let f [P[]] = 1` we accept it.

> **cst: three valid files get another tree than F#'s**
>
> 1. `let 1 & 2 & x = 1`. F# has one `Ands` of three patterns. In a `match`,
>    `a & b & c` is right.
> 2. `let f = fun (C<'t>) -> 1`, a case with a type argument.
> 3. `let y = x<m>:>obj`. With spaces, `x<m> :> obj` is right.

Two more, which I didn't check again: we accept `f x!x` (FS1141, #1059) and
`#r 1uy`, and F# rejects them.

## Checks

On `main` at `6aaa6c4`:
- `cargo fmt --check`, and Clippy on `cst`, `astgen`, `sema` and `corpus-diff`: passed.
- The new grid and `child_views`: 11 passed, none failed.

On the commit before I rebased it from `9dddaa8` (both rebases were clean; of
the new commits on `main`, only #1639's fix touches the parser):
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
- The sweep of `print` and the first six of `sema` passed. Then the run hit its
  time limit, inside `infer-incremental`.
- **Left to CI:** `infer-incremental` and the `sema` sweeps after it, the
  server's sweeps, and `project-corpus-gate.sh`.
