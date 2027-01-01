# Report: an operator that F# refuses in a cast's type

**Where it stands: written and tested, and stopped here because of the quota.** It has had no
Codex round. Not run yet: the random sources against `main`, the corpus sweep, and all `cst`
tests.

**Commit `eb71dda`** on `claude/operators-after-a-casts-type`, one commit on top of
`claude/operand-before-a-swallowed-closer` (`db613cf`).

## What it claims

After the type of `:>`, `:?>` and `:?`, an operator that F#'s grammar reads as a part of the
type, and refuses, is an error. The tree stays as it was. The code is one check, in
`parse_app_type_can_be_nullable`.

**The rule is a little different from the review's of #2462.** `@` and its like are refused after
any type, and not only after an atomic one: `x :> int[] @ y` is an error too. There `@` starts a
type variable, as in `int[] ^a`. Only `| null` ends the type for them. `mod` and its like are
refused after any part of a tuple type, also after `| null`.

## How I know

- `parser_diff_cast_operator_grid`: every operator of one or two characters, and 20 more, after
  35 types in a cast or a type test, 37,905 files. 9,057 were wrong, and none is now.
- 20 files that F# accepts where the operator isn't in the type, such as
  `(x :> int list) @ rest` and `x :> float<m^2>`.
- Undoing each part fails a test: `@` and its like (3,725 files), `mod` and its like (5,024), the
  check after `| null` (308), and the one for a closing bracket (453, and a file of the 20).
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.

## Next

1. The three runs above. Then a Codex round.
2. #2254 goes on top, and gets its casts back.

## Issue to file

> **cst: a member access after a type with an exponent is rejected**
>
> F# accepts `let y = (x :> m^2 . rest)`, and we report an error. The same goes for `m^-2`,
> `m^(1/2)` and `'a^2`. `(x :> m . rest)` is right.
