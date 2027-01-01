# Report: #2231, only the panic (restart)

**Commit `da504fc`** on `claude/a-bad-character-ends-the-members-2231`, one commit on the newest
`origin/main`, `d6fdcd5`: 48 lines of product code in four files. It restarts
`claude/parked-no-panic-on-a-bad-character-2231`, after five rounds there, with the narrower claim
of the independent review.

## The claim

No character that starts no token makes the parser panic or drop the rest of the file. Where one
follows attributes and the parser finds no member there that can carry them, the type's members
end at that character, and parsing goes on after the type.

**What it gives up:** the members after such a character in the same type. `main` loses them too,
with everything else up to the end of the file.

**What it doesn't claim:** linear time. The parser looks for a missing `>]` up to the end of the
file, on `main` too, which has an issue of its own.

## What changed from the parked branch

- The loop that read on inside the type is gone, with its test and its paragraph in the message.
  In its place is the reviewer's diff, as it is.
- `bump_approved_keyword` and its seven uses are unchanged.
- Two new tests:
  - `a_bad_character_after_attributes_ends_the_members`: no `inherit` or `interface` comes from
    such a run, `let after = 1` is kept, and each bad character lies in an error.
  - `a_bad_character_in_a_broken_attribute_is_met_once`: 3 lines and 50 lines of
    `[< \ [< inherit B` both give one attribute list. That holds round 5's case without a clock.
- **The number of files was wrong.** The grid has 5,780, and not 5,440.

## How I know

- **The reviewer compared this diff with `main`** over 2,318,984 parses, in a release build and with
  debug assertions: 503 and 2,100 panics on `main`, and none here. No parse loses text. The same
  trees change as on the parked branch. I didn't repeat that.
- The grid: no panic and no lost text in the 5,780 files, at any file kind or language version, and
  each has an error.
- Leaving out the new `break` fails four of the grid's five tests, and a named file in
  `parser_panic_sweep`. It doesn't fail the one on the 50 lines: that guards against the loop,
  which isn't here any more.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- All `cst` tests: 5,850 passed, none failed.
- The `parser-corpus-diff` sweep and `layout_perturbation_sweep` are running. I'll change this report
  if one fails.

**Left to CI:** the other sweeps, and everything that depends on `cst`.

## PR text

TITLE: Don't panic on a character that starts no token (#2231)

The parser panicked on this, in a release build:

    type T with
     [<
    `
    let x = 1

It looks ahead in the raw tokens for what the attribute list belongs to. The backtick starts no
token and ended that look-ahead, as the end of the file does, so the parser dropped the rest of the
file. Then it came to the `let`, whose text was gone.

Now the type's members end at that character, and parsing goes on after the type. This gives up
the members after it in the same type. Before, they were lost with the whole rest of the file.

With debug assertions it also panicked where a bad character stands between two keywords, such as
`member` and then `` `val `` on the next line. It now reports the missing keyword. A release build
gave an "internal parser error" there, and the same tree.

How it was checked: 2.3 million parses with a bad character in them, before and after. 503 panicked
in a release build and 2,100 with debug assertions, and none does now. 5,780 generated files put a
bad character before each keyword that starts a declaration or a member.

This doesn't claim linear time: the parser still looks for a missing `>]` up to the end of the file.

This is a restart of `claude/parked-no-panic-on-a-bad-character-2231`, which took five rounds. That
branch also read on inside the type, which the issue doesn't need. This one took (number of rounds, to fill in).
