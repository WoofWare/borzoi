# Report: #2254, an operator written right against the `..` of a range

**Commit `089142b`** on `claude/operators-against-ranges-2254`. It is on top of step 1,
`claude/operand-before-a-swallowed-closer` (`db613cf`), which has to land first. It's the
narrower claim that the design review asked for, after Codex's round 3 (on `832cf6f15`).

It no longer conflicts with #2231's branch in the `use` list, as this one imports nothing.
What's left is one line each in `tools/cst-grid-base.sh`: keep both.

## The claim

An infix operator, a cast or `::` after an open range takes the range as its left operand:
`[1..=10]` is `(1..) = 10`. An operator that F# refuses there (`1..@x`) is reported, and its
operand isn't parsed.

**What it doesn't claim:** in a file with such a refused operator, the tree, the number of
errors, or their wording.

## Round 4

`[1.. :> int list @ rest]` is `main`'s gap, and has nothing to do with ranges. I tried `:>`,
`:?>`, `:?` and `:` with 8 types and 30 operators, after `x` and after `1..`: all 960 pairs
have the same verdicts. We wrongly accept `@`, `@@` and `^^` after `:>`, `:?>` and `:?`, with
every one of the types. After `:` we're right.

So the product code is as it was. New in the grid's file: a cast after `1..` may be wrong
only where the same cast after a name is (864 pairs), and two such files by name, which
fail the test once they're right. The commit message has a sentence on it.

## What changed since round 3

- `parse_invalid_prefix_operator` is gone, and with it the change to
  `docs/fcs-divergences.md`. Product code: 36 lines, where it was 132.
- Round 3's `(1..++ -) + t` is step 1's, and fixed there.
- Round 3's other finding: **a wrong verdict or tree now fails the test outright**. The
  manifest holds only what we lose in files that F# rejects, and it's held to a base file.

The review's advice held. The one thing I did otherwise: the base file is made from step
1's parser and not from `main`'s. That is stricter, and the same once step 1 has landed.

## How I know

- `parser_diff_range_operator_grid`, 38,016 files: the verdict is F#'s in all of them, and so
  is the tree in each that F# accepts. Step 1's parser has 9,800 wrong. Every context has a
  file that F# accepts, which the test asserts.
- In those that F# rejects, we lose 1,232 declarations that F# keeps, where step 1 loses
  2,516. 126 have an error in a later declaration, as with step 1. None of these is new.
- Files that F# accepts, by name: all nine shapes of your list, and eight more.
- **70,000 random sources** through `main` (`0b2463e`) and through this:

  | | sources |
  |---|---|
  | F# accepts: now right, `main` was wrong | 5,266 |
  | F# accepts: now wrong, `main` was right | 0 |
  | F# accepts: still wrong | 28 |
  | F# rejects: now agrees with F#, `main` didn't | 638 |
  | F# rejects: now recovers differently from F#, `main` agreed | 74 |
  | F# rejects: we now accept, `main` rejected | 30 |

  The 30 are the ones from before. I took the faults out one by one: each has one that
  `main` accepts in a smaller file with no operator after a `..`. None is new by this
  change alone.

## Issue to file

> **cst: `@` after a cast's type is read as an infix operator**
>
> F# rejects each of these with FS0010, and we accept them:
>
>     let y = [x :> int list @ rest]
>     let y = (x :?> int @@ rest)
>     let y = [x :? int ^^ rest]
>
> In `pars.fsy`, a type goes on with `INFIX_AT_HAT_OP atomicRationalConstant` (an exponent,
> as in `m ^ 2`), and `@`, `@@` and `^^` are that token too. So F# wants a number after them.
> We take them for infix operators on the whole cast. After `:` (`x : int @ rest`) we report
> the error.

You've filed the operand `..3`. As the review says, `[1 = ..3]` is valid too, and `main`
rejects it, so it's the same issue with no open range in it.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The range and prefix operator grids: 36 passed.
- The `parser-corpus-diff` sweep: passed, 4 of 4, and no manifest moves.
- All `cst` tests, before I added this round's test: 5,823 passed, none failed. The new
  test and the rest of its file pass on this commit.
- Each part undone on its own fails a test: the infix operators, the check for a refused
  operator, and its guard for a closing bracket.

No subagent has looked at this version. **Left to CI:** the other `cst` sweeps, and
everything that depends on `cst`.

## PR text

TITLE: Read an operator written against the `..` of a range (#2254)

F# reads `1..` as one token, so in `[1..=10]` the operator is `=`. An open range is a whole
expression to its grammar, so that is `(1..) = 10`, and `[1..<m>10]` is `((1..) < m) > 10`. We
rejected both, as we did any infix operator, `::` or cast after an open range. Now the
operator takes the open range as its left operand.

F#'s grammar takes some operators before an operand (`-`, `+`, `@`, `^` and longer ones), so
those start the upper bound instead. It refuses the ones that are no valid prefix operators
(`1..@x`). We report such an operator and don't read its operand. In a file like that we
don't claim F#'s tree, or how many errors there are or what they say.

How it was checked:
- 38,016 generated files against F#: 9,800 were wrong, and none is now.
- 70,000 random sources against F#. Of those that F# accepts, 5,266 are newly right and none
  is newly wrong. Of those that F# rejects, 638 newly agree with F#, and 74 newly recover in
  another way.
- 30 of the random sources that F# rejects are newly accepted. Each has a fault that `main`
  accepts in a smaller file too: `[- *]`, `[1 :?> int @ t]`, `for i in 1 -> 1 : int, 1` or
  `(1 :?> (int) ..*x[1])`.

Not covered:
- An infix operator before a range that starts with `..` (`[1 = ..3]`).
- `@` and its like after a cast (`[1.. :> int @ x]`), which F# reads in the type and
  rejects. We accept it after a name too (`[x :> int @ x]`).
