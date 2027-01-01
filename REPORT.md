# Report: #2254, an operator written right against the `..` of a range

**Where it stands: waiting for `claude/operators-after-a-casts-type`** (report `cast-operators`).
Round 6's two findings aren't fixed here: `[1..=t :> int mod y]` is accepted, and the exception
for casts in the grid is too wide. Once that branch is under this one, the casts come back as
in round 4, and both findings and the exception go. Nothing below has changed since round 6.

**Commit `d1b919f`** on `claude/operators-against-ranges-2254`. It is on top of step 1,
`claude/operand-before-a-swallowed-closer` (`db613cf`), which has to land first. It's the
narrower claim that the design review asked for, after Codex's round 3 (on `832cf6f15`).

It no longer conflicts with #2231's branch in the `use` list, as this one imports nothing.
What's left is one line each in `tools/cst-grid-base.sh`: keep both.

## The claim

An infix operator or `::` after an open range takes the range as its left operand:
`[1..=10]` is `(1..) = 10`. An operator that F# refuses there (`1..@x`) is reported, and its
operand isn't parsed.

**What it doesn't claim:**
- In a file with such a refused operator, the tree, the number of errors, or their wording.
- Casts. After an open range `:>`, `:?>` and `:?` are as on `main`: an error, or after a
  `yield` a cast of the whole `yield`, where F# casts the range.

## Round 5, and two corrections

Casts are out: 15 lines that leave them alone, and the 864 pairs and the two named files are
gone. The grid lists the files where F# accepts a cast after an open range as an exception:
56 of the 38,016. One that comes out right fails the test, as does reading the cast at all.

**My last report was wrong in two places**, and Codex was right about `mod` and `*+`:
- I wrote that after a cast we wrongly accept only `@`, `@@` and `^^`. `main` also accepts
  `mod`, `*+` and their like. My tool skipped FS0615, FS1141 and FS3383, as I'd once
  entered them as known gaps of `main`, and showed those files as agreeing.
- So "30 random sources newly accepted" was too low as well. I've taken the exemption out
  and measured both versions again. The table below is new.

The grid never had that exemption.

## What changed since round 3

- `parse_invalid_prefix_operator` is gone, and with it the change to
  `docs/fcs-divergences.md`. Product code: 52 lines, where it was 132.
- Round 3's `(1..++ -) + t` is step 1's, and fixed there.
- Round 3's other finding: **a wrong verdict or tree now fails the test outright**. The
  manifest holds only what we lose in files that F# rejects, and it's held to a base file.

The review's advice held. The one thing I did otherwise: the base file is made from step
1's parser and not from `main`'s. That is stricter, and the same once step 1 has landed.

## How I know

- `parser_diff_range_operator_grid`, 38,016 files: outside the 56 casts, the verdict is F#'s in
  all of them, and so is the tree in each that F# accepts. Step 1's parser has 9,800 wrong.
  Every context has a file that F# accepts, which the test asserts.
- In those that F# rejects, we lose 1,244 declarations that F# keeps, where step 1 loses
  2,516. 126 have an error in a later declaration, as with step 1. None of these is new.
- Files that F# accepts, by name: the shapes of your list but for the casts, and eight more.
- **70,000 random sources** through `main` (`3605cf1`) and through this:

  | | sources |
  |---|---|
  | F# accepts: now right, `main` was wrong | 5,233 |
  | F# accepts: now wrong, `main` was right | 0 |
  | F# accepts: still wrong | 61 |
  | F# rejects: now agrees with F#, `main` didn't | 631 |
  | F# rejects: now recovers differently from F#, `main` agreed | 73 |
  | F# rejects: we now accept, `main` rejected | 35 |

  Of the 61, 33 have a cast after a `..`.

  **None of the 35 is new by this change alone.** I shrank each, token by token, as far as
  it was still one that F# and `main` reject and we accept. Each kept a second fault, and
  `main` accepts that fault with no operator after a `..`: an operator after a cast's type
  (`1 :> int @ x`), a `*` with nothing before it (`[- *]`, `(assert*)`), `mod!`, a type
  after `->` in a `for`, or `1:>b("s")`.

## Issues to file

> **cst: an operator after a cast's type is accepted where F# refuses it**
>
> F# rejects each of these, and we accept them, after `:>`, `:?>` and `:?`:
>
>     let y = [x :> int @ t]      // FS0010, also `@@`, `^^`
>     let y = [x :> int mod t]    // FS0615, also `*+`, `*.`, `*=`, `/+`, `/.`, `%+`
>
> In `pars.fsy`, a type goes on with `INFIX_AT_HAT_OP atomicRationalConstant` (an exponent,
> as in `m ^ 2`), and with `INFIX_STAR_DIV_MOD_OP` for the `*` and `/` of a tuple or a
> measure. `@` and `mod` are those tokens too, so F# reads them in the type, and then wants
> a number, or refuses the operator. We take them for infix operators on the whole cast.
> After `:` (`x : int @ t`) we report the error, and plain `*`, `/`, `%` and `^` are right.

> **cst: a cast of an open range is rejected**
>
> `[1.. :> obj]`, `[1.. :?> int]` and `[1.. :? int]` are valid to F#'s parser, and we report an
> error. In `[yield 1.. :> obj]` we report none and cast the whole `yield`, where F# casts
> the range.
>
> `continue_range_expr` leaves a cast alone on purpose, as reading it would accept
> `[1.. :> int @ t]` too. So this waits for the issue above.

You've filed the operand `..3`. As the review says, `[1 = ..3]` is valid too, and `main`
rejects it, so it's the same issue with no open range in it.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The range, `..` and prefix operator grids: passed. Reading the cast fails the grid.

On the commit before, which differs from this in the casts alone:
- All `cst` tests: 5,823 passed, none failed.
- The `parser-corpus-diff` sweep: passed, 4 of 4, and no manifest moves.
- Each part undone on its own fails a test: the infix operators, the check for a refused
  operator, and its guard for a closing bracket.

No subagent has looked at this version. **Left to CI:** the other `cst` sweeps, and
everything that depends on `cst`.

## PR text

TITLE: Read an operator written against the `..` of a range (#2254)

F# reads `1..` as one token, so in `[1..=10]` the operator is `=`. An open range is a whole
expression to its grammar, so that is `(1..) = 10`, and `[1..<m>10]` is `((1..) < m) > 10`. We
rejected both, as we did any infix operator or `::` after an open range. Now the operator takes the open range as its left operand.

F#'s grammar takes some operators before an operand (`-`, `+`, `@`, `^` and longer ones), so
those start the upper bound instead. It refuses the ones that are no valid prefix operators
(`1..@x`). We report such an operator and don't read its operand. In a file like that we
don't claim F#'s tree, or how many errors there are or what they say.

How it was checked:
- 38,016 generated files against F#: 9,800 were wrong. Now 56 are, which all have a cast
  there (see below).
- 70,000 random sources against F#. Of those that F# accepts, 5,233 are newly right and none
  is newly wrong. Of those that F# rejects, 631 newly agree with F#, and 73 newly recover in
  another way.
- 35 of the random sources that F# rejects are newly accepted. Each has a second fault that
  `main` accepts in a smaller file too, such as `[- *]` or `[1 :?> int @ t]`.

Not covered:
- A cast of an open range (`[1.. :> obj]`), which F# accepts and we report. After a cast's type
  we accept operators that F# refuses (`[x :> int @ y]`), and reading the cast would bring
  that to ranges.
- An infix operator before a range that starts with `..` (`[1 = ..3]`).
