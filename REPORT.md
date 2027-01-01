# A `do` block that doesn't end before the next token (part of #2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its first review, before #2275.** Branch `claude/do-block-has-an-end-2124`, one commit, `f944c07ae`, on `main` at `1d7d33f40`. #2275 sits on top of it.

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
- Everything in the new test has F#'s verdict: 7,350 files, with a `do` or `do!` in 13 places, each with 15 kinds of next line at five columns. Where we report the missing end, F# has an error at the same token.

## What it doesn't fix

- **`<- 3` and `:> obj` on the next line,** and a few odd uses of `done` and `end`. 214 files of the table below are still accepted for such reasons. They were before, too.
- **`do!` in parentheses,** which F# accepts and we reject, as `main` does.
- **Loops.** `while` and `for` have the same rule in F#'s grammar, but another function here, and I left them alone. So a loop inside a `do` can still hide the missing end: `do⏎ while a do g()⏎done`. That's worth an issue.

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
| the `recovery` sweep, whose manifest moves | 7 pass |
| all other tests of `borzoi-cst` | running on #2275, which sits on top; its report will have the result |
| the new test without the rule | fails on 553 of its 7,350 files |

## Left to CI

- The tests of `borzoi-sema`, the server, the generator and the printer.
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

A loop inside the `do` can still hide the missing end, as in `do⏎ while a do g()⏎done`.

Part of #2124. #2275 needs this first.

## Verification

- `nothing_follows_a_do_block_before_its_end` compares 7,350 files with F#: a `do` or `do!` in 13 places, with 15 kinds of next line at five columns. Without the rule, 553 of them fail.
- In a wider table of 91,941 files, 2,425 invalid ones are no longer accepted, and nothing else changes.
- Nothing changes in 6,761 real files, or in 205,753 sources from our own tests.
- 13 lines leave `random_edits_recovery`, all broken files that we accepted.
