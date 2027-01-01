# Report: no `/` in a signature's type

Branch `claude/no-slash-in-a-top-type`: one commit, **`2810740`**, on `origin/main` at `e8f9318`. The constraint branch rests on it.

`val f : int / 's`, `let f x : int / 's = 1` and `'T when 'T : (member M : m / s)` are errors now, as in F#.

## F#'s rule, and the change

F# has two grammars for a type. `typ` takes a `/`, as a quotient of measures. `topType`, for a signature and for what a binding returns, has no `/` at all. Our parser already knew which one it was reading, and took a `/` in both. It now takes none in a `topType`: not at the start, not after the first element, and not between elements.

Inside brackets a `typ` starts afresh, so `val f : float<m / s> -> int` and `val f : (m / s)` are read as before.

## How I know

`parser_diff_top_type_slash_grid`, where F# decides each cell:

- **Where a `topType` stands:** 25 places, 10 of them in signature files: `val`, members, `new`, delegates, abstract slots, constraints, return types, accessors, trait calls. Crossed with 12 shapes of type and 25 things that hold a `/`, a `*` or neither: 7,500 cells.
- **Where a `typ` stands,** to show that measures haven't changed: 19 places, 5,700 cells.

We agree with F# in all 13,200. With the change undone, 2,600 and 60 of them fail.

## The independent review

None. It's three conditions in `types.rs`, and the grid covers each place of the rule.

## Checks

On this very commit, all passed: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features, and on `borzoi-cst`'s library alone; its docs with warnings as errors; all of `cargo test -p borzoi-cst` (1,387 unit and 4,416 integration tests); the harness's `hostile::` tests; and the sweeps `recovery` and `parser-corpus-diff`. No manifest moves.

`parser-corpus-diff` was killed the first time, because the machine ran out of memory. I then ran its four tests in two goes, and not all at once as its script does: one had passed before the kill, and the other three passed afterwards.

**Left to CI:** the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate.

## PR text

F#'s grammar has no `/` in the type of a signature or in what a binding returns: only a plain type can be a quotient of measures. We accepted `val f : int / 's`, `let f x : int / 's = 1` and `'T when 'T : (member M : m / s)`, which F# rejects. They are errors now.

Inside brackets a plain type starts afresh, so `float<m / s>` is read as before, wherever it stands.

Tested against F# with a grid of 44 places for a type, and types with a `/` or a `*` in every position.
