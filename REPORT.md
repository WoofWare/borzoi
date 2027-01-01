# Report: a grid for `:` joined to a type application's `>` (part of #2457)

Branch `claude/type-application-colon-grid-2457`: one commit, **`3727145`**, on `origin/main` at `0426843`, which has #2546. It replaces `e887002`, and adds tests only. It also replaces my `claude/parser-shapes-from-real-code-after-type-application`.

**All 11,795 cells agree with F# on `main`.**

## Drop it or keep it?

`prefix_op_after_close_grid` doesn't cover it. That grid's subject is the operator: it has `:` too, but after two type applications only (`f<int>` and `1.0<m>`), before three expressions, in one place. Its new part, `INSIDE_TYPE_ARGS`, is about a second `>`, not about `:`. Only this grid has:

- **What the `>` closes:** several arguments, tuples, functions, anonymous records, nested applications, measures, and comparisons such as `a < b>: int` that must stay comparisons.
- **What follows:** types, where the other has expressions.
- **Where it stands:** parentheses, tuples, lambdas, matches, lists and record fields.
- **Declarations with a `>:` of their own,** such as `let f<'a>: int` and `abstract M<'a>: int`.

I'd keep it: that's where real code has the `:`, and it takes about 10 seconds. But it finds nothing today, so it only guards against later mistakes. Your call.

## What it holds

- `parser_diff_type_application_colon_grid` crosses 17 heads before the `>`, 7 ways to write the `:`, 9 types and 11 places, and adds 14 declarations. F# decides each cell, and its tree is compared where it accepts.
- A second test pins five sources where F# drops the text after the `>`, such as `f<int>:>x`, `f<g<int>>: x` and `let f<'a when 'a :> g<int>>: int = 1`. It fails once we read one as F# does.
- A panic in the comparison that reports no difference fails the test, in both tests.

## How I know that the grid can fail

Over the lex filter that `main` had before #2546, 1,900 of the cells fail.

## The independent review

None: these are tests, and F# gives the answers.

## Checks

On this commit, all passed: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features; every grid of `borzoi-cst`, the new one among them, and the check that every case group is declared; the harness's `hostile::` tests, which check `boundaries.tsv`.

**Not run:** the rest of the `borzoi-cst` suite and the sweeps, as no product code changes.

## PR text

A `:` written straight after the `>` of a type application (`f<int>: int`) is joined to it by the lexer, and has to be split off again. #2546 does that. This adds a grid that holds it to F#: 17 things that the `>` can close, or not, with 7 ways to write the `:`, 9 types after it and 11 places for the expression.

A second test pins five sources where F# drops the text after the `>` and we don't (`f<int>:>x`).

Tests only. Part of #2457.
