# Report: an operator's operand, before a bracket that the lex filter drops

**Commit `db613cf`** on `claude/operand-before-a-swallowed-closer`, one commit on
`origin/main` `3605cf1`. #2254 is on top of it.

## What was wrong

The lex filter drops a closing `)` or `}` from the tokens that it hands the parser. So
where a prefix operator came last in a bracket, the parser took what follows the
bracket for the operand: `(1 = -) + t`, `(1 = !) t`. With nothing after the bracket, the
error for the missing operand stood at the next declaration, and the server gave no
answers there.

## What it does now

An operand can't start past such a bracket, and the error stands at the bracket.

**The design review was right about the four places, and there are three more.** An
argument with `-`, `&` and so on (`f -x`), `&` at that level, and `!`/`~~~` ask
`peek_starts_atomic_expr` and not `peek_is_expr_start`. The guard is now in
`peek_starts_atomic_expr` itself, and the four places share one question with the range
code, `peek_starts_operand` (it was `peek_starts_range_bound`).

## How I know

`operand_before_a_closer_grid`: 17 operators and keywords (`-`, `&`, `^`, `!`, `upcast`,
`lazy`, `fixed`, …), last in 10 brackets, with 19 things after the bracket: 3,230 files.

| | `main` | now |
|---|---|---|
| verdict or tree wrong in a file that F# accepts | 0 | 0 |
| the bracket goes on past its closer | 882 | 0 |
| an error in the next declaration, where F# has none | 1,035 | 0 |
| module-level declarations lost that F# keeps | 257 | 187 |

Each of the seven parts undone on its own fails the grid.

**10 files lose a `let` that they kept**, and the test names them: `seq { 1 = - } let y =
1 in y`. `main` loses that `let` too with the operand there (`seq { 1 = 2 } let y = 1 in
y`). It kept it only by taking the `let` for the operand.

**One older test changed.** `parser_diff_prefix_operator_grid` turned each of our trees
into the form that it compares, even where nothing is compared, and that form has no
operator without an operand. It now does so only for the trees that it compares. Its
manifest doesn't move.

## What it doesn't claim

`(new T)` reports its missing argument at the token after the bracket too. That one isn't
an operator, and I left it.

## Checks

- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- All `cst` tests, on `0b2463e`: 5,818 passed and one failed, the older test above. It
  passes since I changed it.
- All `cst` tests of #2254, which has this commit under it, are running on `3605cf1`. I'll
  change this report if one fails.
- The `parser-corpus-diff` sweep: passed, and no manifest moves.

No subagent has looked at this one. **Left to CI:** the other sweeps, and everything that
depends on `cst`.

## PR text

TITLE: Look for an operator's operand only inside its bracket

The lex filter drops a closing `)` or `}` from the tokens that it hands the parser. So
where a prefix operator came last in a bracket, the parser took what follows the bracket
for the operand:

    let x = (1 = -) + t
    let after = 1

With nothing after the bracket, as in `(1 = -)`, the error for the missing operand stood
at the next `let`, and the server gave no answers in that declaration. Now an operand
can't start past such a bracket, and the error stands at the bracket.

How it was checked: 3,230 files with an operator or a keyword such as `upcast` or `lazy`
last in a bracket, each compared with F#. 882 read past the bracket before, and 1,035 had
an error in the next declaration. None does now.

10 files lose a `let` that they kept, all like `seq { 1 = - } let y = 1 in y`. We lose it
with an operand there too.
