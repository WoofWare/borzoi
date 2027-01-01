# Report: #2231, only the panic

**Commit `ee89bd1`** on `claude/no-panic-on-a-bad-character-2231`, one commit on the newest
`origin/main`, `822ce00`. `claude/backtick-attribute-panic-2231` goes on top of this. I'm
rebasing it, with round 2's two findings fixed.

## Round 2

Both findings are fixed, and no product code changed.

1. **The manifest.** Made again on top of #2593. Two lines of `fsyacc_units_hostile.txt` move.
   Each is the same generated text with another of the hostile long runs at its end (empty
   lines for a comment of `é`, and `中` for `a`), and has the same verdict. I also ran the
   other tests in `cst`, the server and the harness that draw hostile texts, with #2593's
   new one, and they pass. Not the one in `corpus-diff`.
2. **The timing test.** All five short runs now come first, and the long one is held to the
   shortest of them. With the old look-ahead 717 of the 2,312 cells fail. With the new one
   none does, also with six busy loops beside it on four cores. There's no counter of tokens
   looked at that a test outside the crate could read, and CPU time also catches a slow scan
   in another place.

## Round 1: the time a long run takes

The finding is right, and **`main` has the same slowdown** wherever it doesn't panic.
`type T() =⏎    \\\…\ member _.M = 1` with no attribute, in a release build:

| backslashes | `main` | now |
|---|---|---|
| 10,000 | 204 ms | 15 ms |
| 20,000 | 747 ms | 31 ms |
| 40,000 | 2,793 ms | 65 ms |

The reported file, with `[<A>]`, panics on `main` in a release build, so Codex's 10 ms was
probably the time to a panic. It has no tree on `main` to keep. Ours is the one that `main`
gives for the same file without the attribute.

- **The fix is in the look-ahead itself**, as eight callers share it, and the six other places
  that take an approved keyword are behind it. In a file with a lexer error the parser now has
  the place of the next token for each entry, so a run is stepped over in one go. No tree and
  no error changes: I compared the 2.9 million parses below with the version you reviewed, in
  a release build and with debug assertions.
- **The grid has a run before every keyword**: 34 starts in 17 contexts, after nothing, `[<A>]`,
  `static` and `member`, 2,312 cells. A run four times as long may take up to 8 times the CPU
  time. Linear is 4 and quadratic 16.
- **The hostile source texts have such a run** before a `member val`, under `long-run`. Two
  things follow. A test of the directives held that hostile text has no lexer error, and now
  leaves out the backslash. And two lines of a manifest move, as above.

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

On this commit:
- `cargo fmt --check`, and Clippy on `cst` and the harness, all targets and features.
- The grid, every test in `cst` and the server that draws hostile texts, and all of the
  harness's tests.

On the versions before, which differ in the tests and in what `main` has since:
- All `cst` tests passed but three: the two that the hostile text broke, and the timing
  test. All three are fixed, and pass here.
- The `parser-corpus-diff` sweep, 4 of 4, and no manifest moves. The ignored panic sweeps.

**Not run to its end: `layout_perturbation_sweep`** with the new insertions. I stopped it twice
to change this branch. The 2.9 million parses above cover the same insertions, for panics
and for changed trees.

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

A look-ahead that passes over bad characters also took time that grows with the square of a
long run of them, on `main` too: 2.8 s for 40,000 backslashes before a `member`, and now
65 ms.

How it was checked: 2.9 million parses with a bad character in them, before and after. 504
panicked in a release build and 2,114 with debug assertions, and none does now. Of the
rest, only the files that the parser used to drop the end of have another tree.

How well we read on in such a file is for the next change.
