# Report: #1864 and #2250, a quoted emoji is no character literal

**Commit `85aead6`** on `claude/emoji-in-comment-2250`, one commit on
`origin/main` `4f38c3a`. #1864 and #2250 are the same mistake, and this fixes
both.

## What it claims

In `lex.fsl`, `char` holds one UTF-16 unit, and a character above U+FFFF is
two. We took any one character. Now we don't, in either place:
- **Inside a block comment**, where the comment then ended elsewhere:
  `(* '😀'"' *)` ran on past its `*)`, and the code after it was lost with no
  error.
- **Outside a comment**, where we accepted `'😀'` and F# rejects it. #1864
  asked about this, and the earlier attempt didn't look.

I started from the test in `claude/comment-characters-2250`, and checked it
again.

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
  apart. The first token after the comment shows where it ends. On `main`, 2
  end elsewhere.
- The same characters in quotes, in seven places a constant can stand, 308
  sources: on `main`, 14 have the wrong verdict.
- Each half undone on its own fails its own test, and not the other's.

## What the subagent found

Nothing that the commit breaks. It compared 210,000 random comment bodies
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

On this commit, which changes only the test since round 1:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The four tests of `lexer_comment_end_grid`: passed. Undoing the change inside comments
  fails the first, and undoing the one outside them fails the other two that it should.

On the same change at `9dddaa8`:
- All `cst` tests: 5,654 passed and 85 failed, all in `print_roundtrip`. I had
  overloaded the machine, and its F# process ran out of its 120 seconds. Alone,
  all 446 `print_roundtrip` tests passed.
- Clippy on the workspace, Clippy on `cst` without features, and both
  documentation builds passed.

**Left to CI:** the full `cst` tests on today's `main`, the sweeps, and everything that
depends on `cst`.

## PR text

TITLE: Don't read a quoted emoji as a character literal (#2250, #1864)

A character literal holds one UTF-16 unit in F#, and a character above U+FFFF is two.
We took any one character.

Inside a block comment, that put the comment's end in the wrong place. In
`(* '😀'"' *)` we skipped `'😀'`, took the `"` for the start of a string, and lost the
code after the comment with no error. Outside a comment, we accepted `let c = '😀'`,
which F# rejects. Now neither place reads such a character as a literal.

How it was checked: 1,624 comments and 308 quoted characters, generated from the
classes of characters that F#'s rules tell apart, each compared with F#. On `main`, 2
comments ended elsewhere and 14 quoted characters had the wrong verdict.

Not covered: an attribute with such a literal in its argument is lost, as it is for any
other character there that starts no token. The declarations are kept.
