# A `do` block that doesn't end before the next token (part of #2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its third review, before #2275.** Branch `claude/do-block-has-an-end-2124`, one commit, `1ddd83e18`, on `main` at `1d7d33f40`. It merges cleanly with today's `main` (`814728031`), but I haven't run anything on the two together. #2275 sits on top of it, at `ddf58c5ba`.

## Since the second review

**1. The test now requires the error.** If the next token is left of the block and right of the `do`, and F# has an error at it, we must report the missing end there. Without the new error, 6,236 of the 15,680 files fail, where only some did before.

The exceptions are named in the test. At a `)` or `}`, the layout filter ends every block that's open, and the `do` with them, so there's no missing end. A `with` does that up to its `match` or `{`, and an `in` inside braces. And after `static do`, the next line in this table is left of the `do`.

**2. One error for one token.** An error that says only "unexpected token" or "unsupported token" is left out if another error starts at the same token. That's in the one place where the parser hands out its finished list, so it's the same for every construct, and can't change how anything is parsed. No unit test and no manifest noticed. The test requires it here; without it, 5,030 files fail.

If the other error names something else that's missing, such as "expected `}`", both stay.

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

The source change is one small function, called in two places.

## What I claim

- **No valid file changes:** none is newly rejected, and none gets another tree.
- **No file changes its verdict because of the left-out errors,** as another error always stays at that token.
- Everything in the new test has F#'s verdict: 15,680 files, with a `do` or `do!` in 13 places, each with 32 kinds of next line at five columns. Where we report the missing end, F# has an error at the same token. Where the end is missing and F# has an error, we report it.

## What it doesn't fix

- **`<- 3` and `:> obj` on the next line,** and a few odd uses of `done` and `end`. 214 files of the table below are still accepted for such reasons. They were before, too.
- **`do!` in parentheses,** which F# accepts and we reject, as `main` does.
- **Loops.** `while` and `for` have the same rule in F#'s grammar, but another function here, and I left them alone. So a loop inside a `do` can still hide the missing end: `do⏎ while a do g()⏎done`. You're filing an issue for that.

## How I know

Against `main` at `1d7d33f40`:

| files | no longer accepted | newly accepted | valid files that change |
|---|---|---|---|
| 91,941: 19 bodies, 26 next lines, 13 places | 2,425 | 0 | 0 |
| 205,753 from our own tests | 0 | 0 | 0 |
| 6,761 real files | 0 | 0 | 0 |

## The subagent

It had the code and the issue, and compared 1,254,000 files with trees and errors. 36,405 of them change.

- **No valid file changes, and no invalid one is newly accepted.** F# reports an error in all 36,405.
- It found one false example in my commit message: `let y =⏎  do f()⏎    , 2` is valid, as a comma may stand left of the block. I've taken it out, and corrected two comments.
- In 8 files, the new error is the only one, and F# has its error elsewhere. We accepted all 8 before. F# has an earlier mistake in each that we miss, such as `-do f()`.
- Where F# gives up after another error, we may report the end of a later `do` as well. That's 1,593 files that were rejected anyway.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,386 pass |
| `borzoi-cst`: all other tests | 4,392 pass |
| the `recovery` sweep, whose manifest moves | 7 pass |
| `borzoi` (the server): unit tests | 1,274 pass |
| `borzoi` (the server): all other tests | 842 pass |

**Each part undone by itself,** with the new test:

| undone | files that fail, of 15,680 |
|---|---|
| the new error | 6,236 |
| its place, if the layout filter took the token out | 504 |
| leaving out the general error | 5,030 |

## Left to CI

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

The parser then often said "unexpected token" at the same place. An error that says only that is now left out, for any construct, if another one there says why.

A loop inside the `do` can still hide the missing end, as in `do⏎ while a do g()⏎done`.

Part of #2124. #2275 needs this first.

## Verification

- `nothing_follows_a_do_block_before_its_end` compares 15,680 files with F#: a `do` or `do!` in 13 places, with 32 kinds of next line at five columns.
- In a wider table of 91,941 files, 2,425 invalid ones are no longer accepted, and nothing else changes.
- Nothing changes in 6,761 real files, or in 205,753 sources from our own tests.
- 13 lines leave `random_edits_recovery`, all broken files that we accepted.
