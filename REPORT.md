# A `do` block that doesn't end before the next token (part of #2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its fifth review, before #2275.** Branch `claude/do-block-has-an-end-2124`, one commit, `63e89def7`, on `main` at `814728031`. #2275 sits on top of it.

## Since the fourth review

**1. The general filter is gone.** Only an "unexpected token" on exactly the new error's token is left out. The new errors are now in a list of their own, so the rules around a `do` can't see them and go on as before. I found a file where they didn't: in `let y = lazy do a + b⏎              type⏎   [<`, the new error made us lose three others.

**Every other error of `main` is still there, and no tree changes.** I compared both, error by error, in 856,395 files: all the tables below, and every source of our own tests. 112,485 errors are left out, each on the same token as a new one.

**2. The older gaps** now only excuse whether we accept the file. Everything else is asked of every file.

**3. My own look** was a random search: a `do` in 35 places, with 47 kinds of block and up to three lines from 142 kinds after it. It found one flaw in 56,000 files, now fixed: in a `namespace`, a `done` under the `do` has a separator before it, and our error stood on that empty place, next to a second one on the `done`. The table now has a `namespace`, and a `do` in a `do`.

**4. The test asks for more.** Undoing that last fix made no test fail at first: the files were in the table, but only a line between the `do` and its block had to have a single error. Now that holds wherever we report the missing end, and eight files fail without the fix.

What the search still shows:

- After an `#endif` with no `#if`, F# reads nothing more, and we read on. So any of our errors after one can be too many, this one too. F# rejects those files at the `#endif`, and so do we.
- No file where the end is missing and we say nothing at that token, apart from the known gaps.

**A correction:** I said that 2124g should fix `type⏎U = int` in one column. It doesn't. It gets F#'s tokens there, but our parser then skips the separator before the `U`.

## Since the third review

**1. An end after a hidden token.** In `do ()⏎  type⏎U = int`, the layout filter takes the `type` out of its stream, and ends the `do` at the `U`. That's too late, and F# rejects the file at the `type`. The end now counts only if no raw token stands before it, so we report that too.

**2. An unfinished string or comment.** We report no missing end before one. F#'s lexer then reads nothing but the end of the file, which ends the `do`. If a hidden token comes first, as in `type (* a`, our error stays, as F# has one at the `type` too.

**The table got these:**

- a declaration's first word alone on its line: `type`, `module`, `namespace`, `let`, `open`, `exception`, `extern`
- what the lexer rejects at once, such as `\`, ``` ``a ```, `1zz`, `300uy` and `a#`
- nine kinds of unfinished string or comment
- a hidden token with something else behind it, such as `) : unit`, `type (* a` or `type \`
- directives: `#endif`, an `#if` with and without its end, `#nowarn`, `#r`, `#line`
- an interpolated string with an open `{`. F# reads its first part as a token, so the `do` isn't over there and our error stays

**Two older gaps** came up. Both are there without any `do`. The test knows their files, and fails if we get one of them right:

- We accept `type⏎U = int` with both lines at the same column, and F# rejects it. 2124g doesn't fix it.
- F# reports nothing for a file that ends in a bare `type`, `open` or `exception`, and we do. I'd leave that alone.

## Since the second review

**1. The test now requires the error.** If the next token is left of the block and right of the `do`, and F# has an error at it, we must report the missing end there. Without the new error, 6,236 of the 15,680 files that the test had then fail, where only some did before.

The exceptions are named in the test. At a `)` or `}`, the layout filter ends every block that's open, and the `do` with them, so there's no missing end. A `with` does that up to its `match` or `{`, and an `in` inside braces. And after `static do`, the next line in this table is left of the `do`.

**2. One error for one token.** That was the general filter, which is gone now.

## Since the first review

- **The place of the error** is the `type` or `module` that the layout filter takes out of its stream. That's `Parser::next_token_span`, a small helper for "something is missing before the next token". About 140 other places in the parser take the filtered token's place.
- **`boundaries.tsv`** has a row for the test.

## Why it's a branch of its own

The fourth review of #2275 found that we newly accept `  let x = 1⏎do f()⏎  : unit`. You asked me to take `do` out there, and then to look at all files with such a continuation. I did both, and 32 invalid files were still newly accepted: the `do` was the right-hand side of the *second* `let`, as in

```fsharp
  let x = 1
let y =
  do ()
    : unit
```

`main` accepts the last three lines by themselves. So the hole is in `do`, and has nothing to do with #2275. Closing it takes one rule of F#'s grammar.

## What it fixes

F# rejects this file, and `main` accepts it:

```fsharp
let y =
  do f()
    : unit
```

The `:` is left of the block that starts at `f`, so it ends the block. But it's right of the `do`, so the layout filter doesn't end the `do` itself. F#'s grammar always wants that end after the block (`hardwhiteDoBinding` and `hardwhiteDefnBindingsTerminator` in `pars.fsy`). We let it be missing. Now we report the token that comes before it, for `do` and `do!`. If the block has an error already, we report nothing more, as that error may have lost the end.

The source change is one small function, called in two places, a helper for the place of the error, and a list for the new errors.

## What I claim

- **No valid file changes:** none is newly rejected, and none gets another tree.
- **No other error is lost,** and no file changes its verdict because of the left-out ones, as the new error stands on the same token.
- Everything in the new test has F#'s verdict: 48,575 files, with five kinds of `do` block in 14 places, each with 69 kinds of next line at five columns. The two older gaps above are the exception. Where we report the missing end, F# has an error at the same token, or at a separator right before it. Where the end is missing and F# has an error, we report it.

## What it doesn't fix

- **`<- 3` and `:> obj` on the next line,** and a few odd uses of `done` and `end`. 214 files of the table below are still accepted for such reasons. They were before, too.
- **`do!` in parentheses,** which F# accepts and we reject, as `main` does.
- **Three older gaps** leave 361 files of the new, larger table accepted: loops, as below; `type⏎U = int` in one column; and `open g()` or `exception g()`, which we accept with or without a `do`.
- **Loops.** `while` and `for` have the same rule in F#'s grammar, but another function here, and I left them alone. So a loop inside a `do` can still hide the missing end: `do⏎ while a do g()⏎done`. You're filing an issue for that.

## How I know

Against `main` at `814728031`:

| files | no longer accepted | newly accepted | valid files that change |
|---|---|---|---|
| 91,941: 19 bodies, 26 next lines, 13 places | 2,425 | 0 | 0 |
| 296,400: 10 bodies, and after them a hidden token, a lone word or something that the lexer rejects, with more behind it | 330 | 0 | 0 |
| 205,753 from our own tests | 0 | 0 | 0 |
| 6,761 real files | 0 | 0 | 0 |

## The subagent

It looked at the version before the first review, and I haven't sent another for the small changes since. It had the code and the issue, and compared 1,254,000 files with trees and errors. 36,405 of them change.

- **No valid file changes, and no invalid one is newly accepted.** F# reports an error in all 36,405.
- It found one false example in my commit message: `let y =⏎  do f()⏎    , 2` is valid, as a comma may stand left of the block. I've taken it out, and corrected two comments.
- In 8 files, the new error is the only one, and F# has its error elsewhere. We accepted all 8 before. F# has an earlier mistake in each that we miss, such as `-do f()`.
- Where F# gives up after another error, we may report the end of a later `do` as well. That's 1,593 files that were rejected anyway.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,388 pass |
| `borzoi-cst`: all other tests | 4,396 pass |
| the `recovery` sweep, whose manifest moves | 7 pass |
| `borzoi` (the server): unit tests | 1,274 pass |
| `borzoi` (the server): all other tests | **not finished:** 524 of 842 passed, none failed, and then my time limit stopped the run |

On `fcb04d7c3`, the version of the fourth review, all 842 of those passed. I didn't start them again, as they take over an hour here, so that's left to CI.

The unit tests and the `recovery` sweep ran on `7ac15289a`. Its parser is the same, and only the new test differs.

**Each part undone by itself,** with the new test:

| undone | files that fail, of 48,575 |
|---|---|
| the new error | 18,039 |
| its place, if the layout filter took the token out | 4,490 |
| its place, if the layout filter put a separator before the token | 8 |
| an end after a hidden token is too late | 544 |
| no error before an unfinished string or comment | 3,168 |
| an error before anything else that the lexer rejects | 1,056 |
| an error before a hidden token with an unfinished one behind it | 704 |
| no second error if the block has one already, a missing end included | 87 |
| that a missing end counts for that | 87 |
| leaving out the general error | 16,360 |

## Left to CI

- The rest of the server's tests, as above.
- The tests of `borzoi-sema`, the generator and the printer.
- The other corpus sweeps, the project gate, and macOS.

## PR text

TITLE: Report a `do` block that doesn't end before the next token

F# rejects this file, and we accepted it:

```fsharp
let y =
  do f()
    : unit
```

The `:` is left of the block that starts at `f`, so it ends the block. But it's right of the `do`, so the layout filter doesn't end the `do` itself, and F#'s grammar has no rule for a `do` without that end. We let it be missing, and read on. The same goes for `do!`, and for other tokens there, such as `then g()` or `= 3`.

We now report the token that comes before the end, where F# does.

The parser then often said "unexpected token" about the same token. We leave that out now, as the new error says why. No other error changes.

A loop inside the `do` can still hide the missing end, as in `do⏎ while a do g()⏎done`.

Part of #2124. #2275 needs this first.

## Verification

- `nothing_follows_a_do_block_before_its_end` compares 48,575 files with F#: five kinds of `do` block in 14 places, with 69 kinds of next line at five columns. They include hidden tokens, directives, and what the lexer rejects.
- In a wider table of 91,941 files, 2,425 invalid ones are no longer accepted, and nothing else changes. In another of 296,400 with hidden tokens and lexer errors, that's 330.
- Every other error that we reported before is still there, and no tree changes, in 856,395 files.
- Nothing changes in 6,761 real files, or in 205,753 sources from our own tests.
- 13 lines leave `random_edits_recovery`, all broken files that we accepted.
