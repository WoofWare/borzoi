# Report: #2231, the parser panics after a character that starts no token

**Commit `e2ad13c`** on `claude/backtick-attribute-panic-2231`, one commit on
`origin/main` `780c355`.

**It conflicts with `claude/operators-against-ranges-2254`** in one place: the
`use classify::{…}` list in `parser/mod.rs`. Keep both edits: that branch adds
`op_text_starts_minus_expr`, and this one removes `raw_trivia_kind`.

## What was wrong

It isn't only debug builds. Without debug assertions, `main` still panics
("token range 30..29 out of bounds") on 352 of the 3,960 cells that the new grid
had when I measured it.

The parser decides from the raw tokens and then takes tokens from the lex
filter's stream. A character that starts no token was an entry in both, and some
look-aheads passed over it while others stopped there. When they disagreed, the
parser took the character as the keyword.

## What it does now

The parser sees such a character in neither stream. It still gets its error and
its `ERROR` token. The layout separator that the filter made for it goes too.

The search you asked for found three more mistakes of the same kind, fixed here:
- `[<A⏎module exception E` took a layout token as the `exception` or `extern`.
- A layout token inside `('T or int)` of a trait call was taken as the `'`.
- After an attribute list with nothing to attach to, a bad character was taken
  for the end of the file, and the rest of the file was dropped.

And the lex filter didn't count such a character as the token before the next
one. F#'s stream shows that it does.

## This is my second design

The first handled the character at each place. A subagent showed that it lost
class members that F# and `main` both keep, for example the member after a bad
character that follows a record. I replaced it with the rule above. On that
subagent's 11,456 cells, against `main` built without debug assertions:

| | first design | this one |
|---|---|---|
| panics (`main`: 121) | 0 | 0 |
| cells that keep more than `main` | 761 | 1,381 |
| cells that differ for the worse | 1,231 | 279 |

(I took these figures before three small fixes that the sweeps and the second
review led to. The second subagent ran the same cells again after two of them.)
About 210 of the 279 keep every declaration. In most of those,
`[<A>]⏎`⏎let x` attaches the attribute to the `let`, where F# makes two.

## What it doesn't claim

- **F# reads a lone backtick as an identifier**, with an error (`lex.fsl:736`).
  We read no token. Worth an issue.
- **A bad character that is the first thing in a block, further right than the
  rest**, ends the block, and the members after it are lost. F# keeps them, and
  `main` did by luck. About 65 of the 279 cells.
- **A bad character at the start of a line, inside a `let`'s block**, ends the
  `let`, and the rest of the file is read into the expression after it. F# loses
  it too, and `main` didn't.

## How I know

- `lexer_error_before_keyword_grid` (new): a backtick or a backslash, in five
  places, before each of 34 starts of a declaration or a member, in 12 contexts:
  4,080 files. None panics or loses text at any file kind or language version.
  Each is compared with F# on its declarations and on the names that are left.
  The manifest pins what differs, one line for each cell. Most lines are a
  member after something that can't stand in a class, such as a `type`.
- `layout_perturbation_sweep`: the sweep over the tests' snippets now also
  inserts bad characters, and a new one makes two to four random edits to each.
  The last run on this commit: 12.7 million parses at every gap, and 1.8 million
  with random edits, none of which panics. The cst sweeps take about two minutes
  longer than before.
- Each part undone on its own fails a test.

- **Three lines of `parser_corpus_diff` moved**, all files with bad characters.
  Two are better: `Type 10.fs` and `E_UnexpectedCharInTypeName01.fs` each have
  one more declaration that agrees with F#'s, and are now graded `exact`. `Unfinished escaped ident 01.fs`
  reads worse (`3/3/16` to `1/1/16`), but no declaration is lost: all of its
  `do`s are there, as on `main`. "Expected expression after `do`" is now
  reported at the next `do`, where `main` reports it for an empty `do` too, and
  the comparison doesn't grade a declaration that an error touches.
- **One test of the server changed its input.** The test counts the parser's
  steps as errors double, up to 2,000. ``x ` `` repeated on one line used to be
  many short pieces. Now it's one call with 2,000 arguments, which is deeper
  than the parser goes. The input is now ``x `; ``.

## What the subagents found

The first: the losses above, in the first design. The second, on this design:
- **One regression, fixed:** a bad character between a `let` and an operator at
  the start of a line made the `let` take the rest of the file as its body.
- 31,051 cells in expressions, patterns, types and attributes, against F# and
  `main`: 8,258 keep more names than `main`, and 5 keep fewer. 64 lose a
  declaration that F# and `main` keep; the fix above removed 5 of them, and 39
  are the attribute that attaches to the next declaration.
- 361,064 sources with 385,716 lexer errors: each error is reported exactly
  once, and no such file is accepted. Time is linear in the number of errors.
- It hit one panic that is also on `main`: the one that
  `claude/number-with-measure-pattern` fixes.

## Checks

`main` came to conflict with this, so I rebased it. `main` now has the lex filter
decide whether an operator is a prefix operator, so my change to the parser's
own look-ahead for that is gone. The rest is as before.

On this commit:
- `cargo fmt --check`, and Clippy on `cst` and the server: passed.
- All `cst` tests: 5,795 passed, none failed.
- The `parser-corpus-diff` sweep: passed, 4 of 4, with the same three lines moved.
  (Its first run was killed for lack of memory, as I ran too much at once.)
- The `layout-perturbation` sweep, which this commit extends: passed.

On earlier bases, with the same change:
- The panic sweeps, built as CI builds them: 6 passed.
- The server's 96 diagnostics tests passed, with the changed input.
- Clippy on the workspace, Clippy on `cst` without features, and both
  documentation builds passed. That was before I changed the server's test.

**One run over all four of my branches, merged locally** (never pushed), on the
old base:
- Tests of everything that depends on `cst` (`print`, `sema`, the server and the
  rest): all passed but one, `steps_grow_with_the_errors_not_their_square` in
  the server. #2231 caused it, and it's fixed there.
- The `cst` sweeps: all passed but `parser-corpus-diff`, where three lines moved.
  They are #2231's too, and explained in its report.
- The sweep of `print` and the first six of `sema` passed. Then the run hit its
  time limit, inside `infer-incremental`.
- **Left to CI:** `infer-incremental` and the `sema` sweeps after it, the
  server's sweeps, and `project-corpus-gate.sh`.
