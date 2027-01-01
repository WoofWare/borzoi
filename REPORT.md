# Report: #2231, only the panic

**Commit `3d35aa7`** on `claude/no-panic-on-a-bad-character-2231`, one commit on the newest
`origin/main`, `0bd00bc`: 63 lines of product code in four files.
`claude/backtick-attribute-panic-2231` goes on top of this. I'm rebasing it, with round 2's two
findings fixed.

## Round 4

Right, and a serious one: the loop now reports an error at each character that it takes, in
`main`'s words. I ran the rule over all 2,898,490 parses, for `main` and for this:

| | `main` | now |
|---|---|---|
| a bad character and no error at all | 0 | 0 |
| a bad character that lies in no error, though there's another error | 84,471 | the same ones |
| panics | 504 | 0, and all 504 obey the rule |

- **So the rule can't be asserted outright here.** `main` breaks its second half, in ``(^T`)`` for
  example, and those errors have to stay `main`'s. What holds is that no parse is worse than
  on `main`. The version you reviewed had 47 that were, and 98 of the 504.
- The first row leaves out 3,368 parses whose bad character is in an `#if` branch that isn't
  compiled.
- **Main's tree and errors** are the same for every file that doesn't panic, but for the 3,362
  that it drops the end of, as before. Both builds, on today's `main`.
- **In the tests:** each of the grid's 5,440 files has an error, and in the files with attributes
  before an `inherit` or `interface` each bad character has its own. Both fail without the fix.

## Round 3

1. **Fixed from its cause.** Where an item was found past bad characters, after attributes
   that it can't have, those characters are now taken first, as errors, with any attribute
   lists between them. Then the item is read at its own keyword. That's 25 lines with round 4's. A new test
   checks that `inherit B()` and `interface I` come out as one item each.

   This can't be done for all eight callers here. `main` doesn't panic on `\\ member M`, say, and
   its tree makes a member of each backslash, which has to stay. It does go in the next
   change, whose parser never stands on a bad character.
2. **Round 1's other parts are gone**: the index of the next token, the clock for CPU time, the
   timing test, and the hostile text with its manifest lines.

   **I didn't put the run into `repetition_shapes`.** Each of those has to parse without an
   error when it's short, and `sema` and the server walk the same list. No file with a bad
   character does. The new test holds the tree instead: one bad character is one token.

**How long it takes** (release build, 8,000 of each):

| before the item | `main` | now |
|---|---|---|
| `[<A>] \\\…\ inherit B()` | 6 ms | 3 ms |
| `[<A>] \ [<A>] \ … inherit B()` | 30 ms | 24 ms |
| `\\\…\ member _.M = 1` | 120 ms | the same |
| `[<A>] \\\…\ member _.M = 1` | 122 ms | the same |
| `[<A>] \ [<A>] \ … member _.M = 1` | 1,063 ms | the same |

The last three grow with the square, as on `main`. I don't think they need an issue: I've
tried the single run on the next change, and there it's linear before every keyword.

**Yes, the panic can be had alone.** Nothing else changes but one kind of file, below.

## A correction

My earlier text said that `member val` after a backtick panics in a release build. **That's
wrong.** There the parser already turned it into an "internal parser error". In a release
build there is one cause, and it is another one.

## What a user can hit

    type T with
     [<
    `
    let x = 1

The parser looks ahead for what the attribute list belongs to. The backtick ended that
look-ahead as the end of the file does, so the parser dropped the rest of the file, and
then came to a `let` whose text was gone. Now only the end of the file counts as the end.

## With debug assertions

`member`, then `` `val `` on the next line: one look-ahead read past the backtick and
approved the `val`, and the parser took a layout token for it. Seven places take a keyword
that such a look-ahead approved. They now report it as missing if a layout token stands
there.

I first corrected the look-ahead itself, as you described. That changed 496 files that
never panicked, since in some of them the bad character is taken as the first of the two
keywords. So the check is where the keyword is taken.

## How I know

I took 1,449,245 sources: the 5,440 files of the grid, and a bad character in nine ways at
each gap of the tests' snippets. Each was parsed as an implementation and as a signature
file, on today's `main` and with the fix, and I compared a hash of the whole tree and of every
error.

| | release build | debug assertions |
|---|---|---|
| panicked on `main` | 504 | 2,114 |
| panics now | 0 | 0 |
| same tree and errors as on `main` | 2,893,014 | 2,893,014 |
| changed, and didn't panic on `main` | 4,972 | 3,362 |

- **3,362 of the changed ones** are exactly the files that `main` dropped the end of: for
  each I checked that `main` did that, and that we don't. This can't be split off, as
  whether such a file panics depends only on what comes after.
- **The other 1,610 in a release build** are the ones that panic with debug assertions. Each
  has the same tree and the same other errors. "Internal parser error" became "expected
  `val`", or the like.

**The grid can't assert this by itself**: it would need `main`'s parser, or a manifest of
every tree, which each later change to the parser would move. So the comparison is a
measurement, and what stays in the tests is:
- `lexer_error_before_keyword_grid`: no panic and no lost text in the 5,440 files, at any
  file kind or language version; and the two declarations after the file above are kept.
- Eight named files in `parser_panic_sweep`.
- `layout_perturbation_sweep` inserts a backtick in six ways too.

Undoing the first fix, and each kind of the second, fails these tests.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features.
- The grid and `parser_panic_sweep`: 10 passed.
- The 2.9 million parses, in both builds.

On the version before, which differs in round 3's part and in what `main` has since: all `cst`
tests, but for the three that round 1's tests had broken; the `parser-corpus-diff` sweep, 4
of 4; and the ignored panic sweeps.

The `parser-corpus-diff` sweep, `layout_perturbation_sweep` and all `cst` tests are running on
this commit. I'll change this report if one fails.

**Left to CI:** the other sweeps, and everything that depends on `cst`.

## PR text

TITLE: Don't panic on a character that starts no token (#2231)

The parser panicked on this, in a release build:

    type T with
     [<
    `
    let x = 1

It looks ahead in the raw tokens for what the attribute list belongs to. The backtick
starts no token and ended that look-ahead, as the end of the file does, so the parser
dropped the rest of the file. Then it came to the `let`, whose text was gone. Now only the
end of the file counts as the end.

With debug assertions it also panicked where a bad character stands between two keywords,
such as `member` and then `` `val `` on the next line. It now reports the missing keyword. A
release build gave an "internal parser error" there, and the same tree.

Where attributes stand before an item that can't have any (`[<A>] \ inherit B`), the bad
characters are now errors on their own, and the item is read at its keyword.

How it was checked: 2.9 million parses with a bad character in them, before and after. 504
panicked in a release build and 2,114 with debug assertions, and none does now. Of the
rest, only the files that the parser used to drop the end of have another tree.

How well we read on in such a file is for the next change. So is the time that a very long run
of bad characters takes before a `member`, which grows with the square of its length as
before.
