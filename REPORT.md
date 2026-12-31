# Report: #1864 and #2250, a quoted emoji is no character literal

**Commit `50b31a7`** on `claude/emoji-in-comment-2250`, one commit on
`origin/main` `066dfe0`. #1864 and #2250 are the same mistake, and this fixes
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

- An attribute with such a literal in its argument (`[<A('😀')>]`) is lost,
  where F# keeps it. The declaration after it is kept. The same happens for
  `'\'` there on `main`. A test lists these four cells, and
  fails when they improve.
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

It found these gaps, all on `main`, and none about such characters. I didn't
check them again, or look for their issues:
- We reject, F# accepts: a first line indented more than the next
  (`␠␠let x = 1⏎let w = 1`), `let x = f<'a>> 1`, `let x = ^y`, `"a"#1`.
- We accept, F# rejects: `let x = $"a}b"`, a lone `\r`.
- A lone `\r` in a skipped `#if` branch makes us read an `#endif` after it as
  real.

## Checks

On the newest `main` (`066dfe0`):
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The new test and the new `fsyacc_*` tests: still running
  when I wrote this. I'll change this report if one fails.

On the commit before I rebased it from `9dddaa8` (the rebase was clean, and none
of the five new commits on `main` touches the parser itself):
- All `cst` tests: 5,654 passed and 85 failed, all in `print_roundtrip`. I had
  overloaded the machine, and its F# process ran out of its 120 seconds. Alone,
  all 446 `print_roundtrip` tests passed.
- Clippy on the workspace, Clippy on `cst` without features, and both
  documentation builds passed.

**One run over all four of my branches, merged locally** (never pushed), on the
old base:
- Tests of everything that depends on `cst` (`print`, `sema`, the server and the
  rest): all passed but one, `steps_grow_with_the_errors_not_their_square` in
  the server. #2231 caused it, and it's fixed there.
- The `cst` sweeps: all passed but `parser-corpus-diff`, where three lines moved.
  They are #2231's too, and explained in its report.
- The sweeps of `print`, `sema` and the server were still running when I wrote
  this, with `project-corpus-gate.sh` after them. **Left to CI.** If they find
  something, I'll push the fix and change this report.
