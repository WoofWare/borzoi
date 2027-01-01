# Report: #2231, the parser panics after a character that starts no token

**Where it stands: work in progress at `8ea00ff`, stopped because of the quota. Don't review it
yet.** The text below describes the version before (`f6ffd60`).

Done since:
- It's on top of the parked panic fix, `c3d46dc`. It needs a rebase onto the restart,
  `claude/a-bad-character-ends-the-members-2231`.
- Codex round 2's first finding: a separator after a bad character stays if a `)` or `}` that the
  filter swallowed comes before the next token.
- Round 2's second finding: only syntax errors are left out after a bad character (what F# reports
  as FS0010), and not errors about what was read. A test has `let a = 1` and `and b = 2` after a
  backtick.
- What follows ``module `M =`` is kept.
- **The release-build claim is corrected** in the commit message. `member val` after a backtick
  never panicked in a release build.

Open:
- **`lexer_error_before_keyword_grid` fails**: eight lines of its manifest have to be made
  again, all of them better. Its base file comes from the parked panic fix.
- Of 1.4 million damaged files, 586,294 have fewer names that are only debris, and 9,214 have
  more. F# has the name in 3,129 of those. They are mostly a backtick on a line of its own
  between `member` and the name.
- All the checks, and the figures in the text for the pull request.

---

**Commit `f6ffd60`** on `claude/backtick-attribute-panic-2231`, one commit on
`origin/main` `870379e`. This is the answer to Codex's round 1 (on `ada2c4860`).

**It conflicts with `claude/operators-against-ranges-2254`** in one place: the
`use classify::{…}` list in `parser/mod.rs`. Keep both edits: that branch adds
`op_text_starts_minus_expr`, and this one removes `raw_trivia_kind`. Whichever lands
second, I'll rebase it.

## What was wrong, and what it does now

The parser decides from the raw tokens and then takes tokens from the lex filter's
stream. A character that starts no token was an entry in both, and some look-aheads
passed over it while others stopped there. When they disagreed, the parser took the
character as the keyword, and could panic, in a release build too.

Now the parser sees such a character in neither stream. It still gets its error and
its `ERROR` token.

## Round 1's findings

1. **The lost declaration** (``f() ` `` and then `let after = 1`). A separator after
   the bad character goes only if no `)` or `}` that the filter swallowed stands
   between the character and the token before it.
2. **The place of the error** (`let x = \` and then `let y = 1`). I left our error
   out, as you suggested: nothing we miss at the token right after a bad character is
   reported, since the lexer's error says it already.
3. **The grid** now has a base file, and is in `tools/cst-grid-base.sh`. Its keys are
   a lost declaration, a lost name, and the property you asked for: an error of ours
   that covers a later line, where F# has no error on that line. Where `main` panics,
   it counts as nothing kept. The grid also gained five contexts: after a `)` or a
   `}`, and after a binding with no body, 5,440 files in all.

**Against the base**, in numbers:

| | `main` | now |
|---|---|---|
| lost declarations | 2,264 | 841 |
| lost names | 2,410 | 761 |
| files with an error in a later declaration | 3,491 | 1,831 |
| all | 8,165 | 3,433, of which 91 are new |

The list of what gets worse began at 618 and is now 91. Part of that is two changes to
what the grid counts, for `main` and for us alike: a declaration that only we keep is
no loss (222 of them), and an error counts on every line that it covers, not only where
it starts. The rest is three small fixes:
- a `with` or a type's `=` whose block holds only the bad character now reads on into
  the members after it;
- a `namespace` right after a bad character on the same line no longer throws away
  the file before it;
- the separator rule looks at the order of the tokens, and not only at the last one.

**The 91 that are left**, in 65 files, are in the grid's `.accepted.txt`:
- 82 at a keyword that can't stand where it is: `extern` (39), `namespace` (22),
  `member M : int` after an accessor's `and` (9), `module` (4), `type` (4),
  `exception` (2) and `open` (2). `main` kept these because it took the bad character
  for the end of the class, or for the keyword.
- 8 in a line that starts with `+`.
- 1 after an `interface J` with no `with` in an object expression.

I also ran the other recovery grids once against base files made from today's
`main`, which are stricter than the ones checked in. None got worse. I left those
files out of this commit: 14 of them are older than `main`, and refreshing them
removes about 34,000 lines. That may be worth a commit of its own.

## What it doesn't claim

- **F# reads a lone backtick as an identifier**, with an error (`lex.fsl:736`). We
  read no token.
- **A bad character at the start of a line, inside a `let`'s block**, ends the `let`,
  and the rest of the file is read into the expression after it. F# loses it too, and
  `main` didn't.

## How I know

- No file of the grid panics or loses text, at any file kind or language version.
- `layout_perturbation_sweep` also inserts bad characters now, and a new sweep makes
  two to four random edits to each snippet.
- Each part undone on its own fails a test. For this round's six parts, the grid
  gains between 25 and 365 lines.
- `parser_corpus_diff`: two lines move, and both are better. The third that my last
  report had, which was worse, is back to what `main` has.
- **One test of the server changed its input.** It counts the parser's steps as
  errors double. ``x ` `` repeated on one line is now one call with 2,000 arguments,
  which is deeper than the parser goes, so the input is now ``x `; ``.

## What the subagents found

Two looked at earlier versions; neither has seen this round's changes.
- The first showed that my first design lost class members that F# and `main` keep.
  The one rule above replaced it.
- The second found one regression, now fixed: a bad character between a `let` and an
  operator at the start of a line made the `let` take the rest of the file. In
  361,064 sources with lexer errors, it found each error reported exactly once, no
  such file accepted, and the time linear in the number of errors.

## Checks

On this commit:
- `cargo fmt --check`, and Clippy on `cst` and the server: passed.
- All `cst` tests: 5,799 passed, none failed.
- The `parser-corpus-diff` sweep: passed, 4 of 4. Its first run failed on one line,
  the one that is back to `main`'s value; I corrected the manifest and ran it again.
- The sweeps that this commit extends, `layout_perturbation` (4) and
  `parser_panic_sweep` (2): passed, on a debug build.
- The server's 96 diagnostics tests: passed.

**Left to CI:** the other sweeps, and everything that depends on `cst` but the
server's diagnostics.

## PR text

TITLE: Read on past a character that starts no token (#2231)

The parser panicked on this, in a release build too:

    type T() =
        `
        member val V = 1

It looks ahead in the raw tokens to decide what a keyword starts, and then takes the
tokens from the lex filter's stream. Both had the backtick, and some look-aheads
passed over it while others stopped there. So it could take the backtick as the
keyword, and the layout token after it as the next one.

Now the parser sees such a character in neither stream. The character still gets its
error and its place in the tree. What we then miss at the next token, we don't
report, since that is often the next declaration's.

How it was checked:
- 5,440 generated files with a bad character before a keyword, against F#. We count
  lost declarations, lost names, and errors in a later declaration where F# has none:
  there were 8,165, and 3,433 are left. 91 are new, nearly all at a keyword that
  can't stand where it is, such as an `extern` or an `open` in a class.
- A sweep puts bad characters into the tests' snippets at every gap, and another makes
  random edits. Neither finds a panic.

Not covered: F# reads a lone backtick as an identifier, with an error. We read no
token there.
