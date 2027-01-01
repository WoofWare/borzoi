# Report: #2231, only the panic

**Commit `0509e09`** on `claude/no-panic-on-a-bad-character-2231`, one commit on
`origin/main` `3605cf1`: 39 lines of product code. `claude/backtick-attribute-panic-2231`
goes on top of this. I'm rebasing it, with round 2's two findings fixed.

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
file, on `main` and with the fix, and I compared a hash of the whole tree and of every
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

- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- All `cst` tests: 5,821 passed, none failed.
- The `parser-corpus-diff` sweep: passed, 4 of 4, and no manifest moves.
- `layout_perturbation_sweep`, with the new insertions, and the other panic sweeps are
  still running on a debug build. I'll change this report if one fails. The 2.9 million
  parses above cover the same insertions.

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

How it was checked: 2.9 million parses with a bad character in them, before and after. 504
panicked in a release build and 2,114 with debug assertions, and none does now. Of the
rest, only the files that the parser used to drop the end of have another tree.

How well we read on in such a file is for the next change.
