# Report: #1864 and #2250, a quoted emoji is no character literal

**Commit `552f7cf`** on `claude/emoji-in-comment-2250`, one commit on the newest
`origin/main`, `cf2f47f`. `callbacks.rs` is `main`'s. What's left is one pattern in
`lexer/mod.rs`, and the grid.

**It may close both issues.** They're both about block comments, which #2586 fixed. But
each says that it's done when a test compares generated comments with F#, and this is that
test. #1864 also asks about a literal outside a comment, which is the product change here.

## What it claims

In `lex.fsl`, `char` holds one UTF-16 unit, and a character above U+FFFF is two. We took any
one character outside a comment, so we accepted `'😀'`, and F# rejects it. Now we do too.

## What it doesn't claim

- An attribute with such a literal in its argument (`[<A('😀')>]`) is lost, where F#
  keeps it. The declarations are kept. The same happens for `'\'` there on `main`.
  **Round 1's finding was on the test for this.** It now pins all three things for
  each of the four files: F#'s units, ours, and the verdict. **Since round 2** it also
  compares both `let`s with those of the same file without the attribute, shape for
  shape. I changed a value and a name to see that it notices: it fails on each.
- No product code uses the `(*)`s that #1864 mentions (F#'s doc-comment "grab
  points"), so there was nothing to change for them.

## How I know

- `lexer_comment_end_grid` (new): 1,624 comments, each form of literal, string
  and bracket crossed with one character of each class that F#'s rules tell
  apart. The first token after the comment shows where it ends. Before #2586, 2 ended
  elsewhere.
- The same characters in quotes, in seven places a constant can stand, 308
  sources: on `main`, 14 have the wrong verdict.
- Undoing this change fails the tests outside comments, and undoing #2586's in
  `match_char_literal` fails the one on comments. Neither fails the other's.

## What the subagent found

It read the first version, which had both halves. Nothing that the commit breaks. It compared 210,000 random comment bodies
(where the comment ends), 105,000 comments in code, holes and `#if`s, and
105,000 quoted characters (verdict and tree) with F#. On one seed it compared
the parent commit too: the change fixes 325 comment ends and adds none.
Two sources that both sides reject now recover differently from F#; with
U+0008 in place of the emoji they differ too.

It found some gaps on `main` that have nothing to do with such characters. I checked
them at `0b2463e`:
- Fixed since: `let x = f<'a>> 1`, `let x = ^y`, and a lone `\r` in a skipped `#if`
  branch.
- `"a"#1`: #1322 has it. F# reads `#1` there as a line directive.
- A first line indented more than the next (#2275), and a lone `\r` (#2574).
- **`let x = $"a}b"` is still wrong, and I found no issue for it:**

> **cst: a lone `}` in an interpolated string is accepted (FS3383)**
>
> F# rejects each of these: "A '}' character must be escaped (by doubling) in an
> interpolated string." We accept them with no error:
>
>     let x = $"a}b"
>     let x = $"a{1}b}c"
>     let x = $@"a}b"
>     let x = $"""a}b"""
>
> F# reports it at the `}` or the text before it, and keeps the declaration. The three
> places in `lex.fsl` are the ones with `lexRBraceInInterpolatedString`. With two
> dollars, `$$"""a}b"""` is valid and `$$"""a}}b"""` is not. We read `$"a}}b"` and
> `$$"""a}b"""` right.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The four tests of `lexer_comment_end_grid`, and `lexer_diff`'s: 33 passed.

**Left to CI:** the full `cst` tests on today's `main`, the sweeps, and everything that
depends on `cst`.

## PR text

TITLE: Don't read a quoted emoji as a character literal (#1864, #2250)

A character literal holds one UTF-16 unit in F#, and a character above U+FFFF is two. We took
any one character, so we accepted `let c = '😀'`, which F# rejects.

Inside a block comment we already read it as F# does, since #2586. Neither issue had a test
that compares generated comments with F#, and this adds it: 1,624 comments, each form of
literal, string and bracket crossed with one character of each class that F#'s rules tell
apart. It also compares the verdict on 308 quoted characters outside comments, of which 14
were wrong.

Not covered: an attribute with such a literal in its argument is now lost, as it is for any
other character there that starts no token. The declarations are kept.

Closes #1864. Closes #2250.
