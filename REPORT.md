# #2457, second part: operators joined to a type application's closing `>`

Branch `claude/operators-joined-to-a-type-application-2457`: one commit,
**`d9358e9`**, on `origin/main` at `6688e48` (which has part 1, #2522).
It replaces `fd52ed7` with the Codex round-2 fixes below. `fd52ed7` had
replaced `36220ce`, cut down after round 1: the round-1 findings were both
about the split-operator record (`f<int>>?+g x`), which is gone.

## Round 2 findings

1. **`let a = f<int - x>y` was accepted.** `parse_type_app_tail` stopped at
   the `-` without an error, and the `>` became a comparison. It now
   reports "expected `>` to close the type arguments" wherever the
   arguments stop before the `>`, as FCS's FS0010 there. The lex filter
   only marks a type application when its search found the `>`, so this
   is the only way to stop short.
   - **New grid cells** (`INSIDE_TYPE_ARGS`): each of 34 tokens the search
     passes over, as `let a = f<int TOKEN x>y`. All agree with F#.
   - **Undo check:** without the error, 10 of them become `we-accept`:
     `-`, `..`, `:>`, `;`, `1`, `"s"`, `'c'`, `null`, `true`, `false`.
   - **Sweeps:** `parser-corpus`, `parser-corpus-diff` and `recovery`
     pass, with no manifest movement.
2. **The test over tails let the implementation say which have a token of
   their own.** It now writes out F#'s exact-match arms of `TyparsCloseOp`
   (`.`, `]`, `..`, `?`, `??`, `:=`, `::`, `&`, `->`, `<-`, `=`, `<`, `$` as
   their own tokens; `-`, `*`, `%`, `%%` as operators). It checks:
   - our split gives exactly that token;
   - we refuse exactly the tails F# drops;
   - an operator tail reads as F# reads it, except some led by `?` or `$`.

## What it does

- **`f<int>:x` is an annotation.** For `>:`, F#'s `TyparsCloseOp` finds no
  token after the `>` and its smash splits off the `:`. So the type
  application closes, and `: x` is a type annotation. Real projects have
  it, for example `(f none<int>: int option)`. Our typar scan now closes
  on `>:` (`classify_typar_scan_token`); the smash already split it.
- **`f<int>>x` compares.** F#'s `declExpr GREATER declExpr` takes either
  kind of `>`, so the second `>` is a comparison. `peek_infix_op` now
  reads `Greater(_)`, not only `Greater(false)`.

## What's gone, from the earlier version

`FilterRun::split_operator_readings`, `SplitOperatorReading`,
`split_tail_reading`, and the parser's `split_operator_reading` and
`op_is_prefix_at`. Also the unit test that pinned `?%` as a prefix and
`$*` as a comparison. Tails led by `?` or `$` are read as on main.

## Evidence

- **Grid** (`prefix_op_after_close_grid`):
  - −20: the `f<int>`/`1.0<m>` cells with `>` and `:` joined now agree
    with F#.
  - +48 pinned, in `JOINED_TO_THE_CLOSE`:
    - `?+` and `?-` joined to a close are `tree` differences. F# reads a
      prefix and accepts; we read an infix.
    - `?%` and `?<` joined to a close are `we-accept`. F# reads a prefix
      and reports FS1208; we read an infix.
  - +24 pinned: `.+` and `:+` joined to a close (dropped tails).
  - `$*` and `$+` show no difference in the grid.
- **Undo check:** with the source reverted and the new grid kept, the 20
  `>` and `:` cells differ again.
- **Unit test** `operator_split_off_a_close_reads_as_fcs_reads_it` now
  describes what F# does and which of it we follow. It takes every tail of
  1–3 operator characters after a `>` and re-implements F#'s
  `TyparsCloseOp`. It checks that:
  - we refuse exactly the tails F# has no token for;
  - our text-based reading matches F#'s except for some tails led by `?`
    or `$`;
  - some such tails exist, so the test fails once we follow F# for all.

## Checks on `d9358e9`

| command | result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo clippy -p borzoi-cst --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | pass |
| strict rustdoc for cst (featureless) | pass |
| `cargo test -p borzoi-cst --lib` | 1381 pass |
| `corpus-sweeps.sh parser-corpus parser-corpus-diff recovery` | pass, no manifest movement |
| `prefix_op_after_close_grid` | pass |

Left to CI, as agreed: the full cst `all` run, sema and lsp, and the
other sweeps.

## For #2457: the family left open

I can't comment on issues; please post this, or keep the issue open with
it.

> **Operators joined to a type application's closing `>`: what borzoi still
> reads otherwise than F#.** F#'s lex filter closes a type application on
> any operator the lexer joined to its `>`, and splits the rest off with
> `TyparsCloseOp` (LexFilter.fs:543). borzoi follows it for `>`, `>>`, `>:`
> (an annotation: `f<int>:x`) and every tail that `TyparsCloseOp` has a token
> for. Two kinds of tail remain, and no real code is known to have either:
>
> 1. **Tails F# has no token for, which it drops.** These are led by `:` or
>    `.`, other than `:=`, `::`, `.` and `..`: `>:>`, `>:?`, `>:?>`, `>.!`,
>    `>.+`, `>:+`, `>.*`, and the same after `>>`. F# closes the
>    application and drops the text, with no error: `f<int>:>x` is
>    `f<int> x`, and `f<g<int>>:int` is `f<g<int>> int`. borzoi refuses to
>    close there and reads one comparison operator. Following F# would need
>    a kind of trivia for dropped operator text in the published tree,
>    which only such files would have.
> 2. **Tails read by their first character.** F# gives a `?`-led tail the
>    token `PREFIX_OP` and a `$`-led one `INFIX_COMPARE_OP`. On its own, F#'s
>    lexer skips a leading `.`, `$` or `?` first, so `?%` is a `%` operator
>    and `$*` a `*` one. borzoi reads the tail as on its own. So
>    `f<int>?+x` is `f<int>` applied to `?+x` in F# and an addition in
>    borzoi. Following F# would need every place in the lex filter and the
>    parser that looks at an operator to know which ones were split.
>
> `prefix_op_after_close_grid` pins the cells of both kinds
> (`JOINED_TO_THE_CLOSE`), and `operator_split_off_a_close_reads_as_fcs_reads_it`
> says which of F#'s readings borzoi follows.
