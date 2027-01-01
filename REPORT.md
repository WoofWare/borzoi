# A missing end of a `do` block, if nothing else is wrong (part of #2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**A restart, ready for its first review, before #2275.** Branch `claude/a-do-block-ends-if-nothing-else-is-wrong-2124`, one commit, `373ae6228`, on `main` at `a8aefb162`.

It restarts `claude/parked-do-block-has-an-end-2124`, which took five rounds. The independent reviewer's verdict is on `claude/cloud-notes-2124-do-block-end`.

## What it does

F# rejects this file, and `main` accepts it:

```fsharp
let y =
  do f()
    : unit
```

The `:` is left of the block that starts at `f`, so it ends the block. But it's right of the `do`, so the layout filter doesn't end the `do` itself. F#'s grammar always wants that end after the block (`hardwhiteDoBinding` and `hardwhiteDefnBindingsTerminator` in `pars.fsy`). We let it be missing.

## What I claim

**If the parser's rules find no other error in a file, a missing end of a `do` or `do!` block is reported, once, at the first place.**

- **No valid file changes:** none is newly rejected, and none gets another tree.
- **No file that `main` rejects loses an error or gets another tree.**

## What I don't claim

- **A missing end beside other errors, or a second one.** F# reports those too. We reject such a file anyway, for the other error or the first end.
- **Nothing else beside it.** The errors of a directive, of a malformed number or of the layout filter come from elsewhere, and don't hide the missing end. After an `#endif` with no `#if`, F# reads nothing more and we read on. So in `do ()⏎#endif⏎  = 3`, we report an end that F# doesn't, next to the `#endif`. That goes for every error of our parser after such an `#endif`.
- **Loops,** see the second issue below.
- **`<- 3` and `:> obj` on the next line,** and a few odd uses of `done` and `end`, are still accepted, as before.
- **`do!` in parentheses,** which F# accepts and we reject, as `main` does.

## The change

- **`error_list.rs`:** the list of errors keeps the first missing end apart, and has it only if it's empty at the end. Rules around the `do` can't see it, so they go on as before.
- **`expr_atom.rs`:** `finish_do_block` takes the end, or records that it's missing. `do` and `do!` both call it.
- **The place** is the next token before the layout filter. That one takes a `type` or a `module` out of its stream, and in `do f()⏎  type⏎U = int` it only ends the `do` after that.

**`next_token_span` in `cursor.rs` is gone,** though the verdict would keep it. It took the earlier of two places, and left out empty ones. No test failed without the second, so I looked closer: `next_non_trivia_raw_at_pos_with_span`, which the parser had already, gives the same errors in all 860,395 files that I tried.

**The arm for an unfinished string or comment** isn't needed, as the verdict thought. The lexer's error is in the list already. The test has nine kinds of them, and so has a larger table.

## How I know

**Against `main`,** with every error and the whole tree compared, 856,395 files:

| files | | no longer accepted | newly accepted | tree changes |
|---|---|---|---|---|
| 19 bodies, 26 next lines, 13 places | 91,941 | 2,425 | 0 | 0 |
| 10 bodies, and after them a hidden token, a lone word or something that the lexer rejects, with more behind it | 296,400 | 330 | 0 | 0 |
| #2275's tables | 255,540 | 170 | 0 | 0 |
| from our own tests | 205,753 | 0 | 0 | 0 |
| real files | 6,761 | 0 | 0 | 0 |

- **Each of the 2,925 has one error,** the missing end, and F# rejects all of them.
- **In 1,002 other files,** the missing end stands beside an error of a directive or of the layout filter. `main` rejects those too, and its errors are all still there.
- **The parked branch accepts and rejects exactly the same files,** and its first missing end is at the same place.

**A random search** on new seeds, with a `do` in 35 places, 47 kinds of block and up to three lines from 142 kinds after it: 43,999 files against `main` and F#.

- No valid file is newly rejected, no tree changes, and no other error is lost or added.
- 249 files have the new error, and F# has one at that place in every one of them.
- In 387 files, F# has an error at a line where the end is missing and we have none there. `main` rejects all of them for something else. That's what I don't claim.
- 65 invalid files are still accepted, mostly with `<- 3`, a loop, or `..3` and `^^ a` on the next line. `main` accepts them too.

## Checks

On the pushed commit:

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,390 pass |
| `borzoi-cst`: all other tests | 4,423 pass |
| the `recovery` sweep, whose manifest moves | 7 pass |

**Each part undone by itself:**

| undone | what fails |
|---|---|
| the new error | 1,032 of the 48,575 files, and the test for two missing ends |
| the place, if the layout filter took the token out | 128 files |
| an end after a hidden token is too late | the same 128 files |
| only the first missing end | the test for two missing ends, and the unit test |
| only if there's no other error | 4,224 files, and the unit test |

13 lines leave `random_edits_recovery`, all broken files that we accepted. They're the same as on the parked branch.

I haven't sent a subagent this time. The one for the parked branch compared 1,254,000 files, and this does less.

## Left to CI

- The tests of `borzoi-sema`, the server, the generator and the printer.
- The other corpus sweeps, the project gate, and macOS.

## Two issues

> TITLE: Report a missing end of a `do` block beside other errors
>
> If nothing else is wrong with a file, we report the first `do` block that doesn't end where F#'s grammar wants it. F# also reports such an end beside other errors, and every one of them:
>
> ```fsharp
> let y =
>   do do f()
>        : unit
>     : unit
> ```
>
> F# has an error at both colons, and we only have the first. If a line `let z = = 3` comes after this, we have only the error in that line.
>
> We reject all of these files either way. So this only matters to somebody who fixes the other error and then sees this one.
>
> `claude/parked-do-block-has-an-end-2124` tried to do it. Each of its five reviews found a problem, mostly with how the new error gets on with others: two errors for one token, an error for a `do` whose end another error had lost, or an enclosing rule that lost its own error.

> TITLE: Report a missing end of a loop's block
>
> F# rejects this file, and we accept it:
>
> ```fsharp
> do
>  while a do g()
> done
> ```
>
> F#'s grammar wants an end after the block of a `while` or `for` too, and the layout filter leaves it out here. `finish_do_block` in `parser/expr_atom.rs` reports that for a `do`. The loops call `consume_block_decl_end`, which lets it be missing.

## PR text

TITLE: Report a missing end of a `do` block if nothing else is wrong

F# rejects this file, and we accepted it:

```fsharp
let y =
  do f()
    : unit
```

The `:` is left of the block that starts at `f`, so it ends the block. But it's right of the `do`, so the layout filter doesn't end the `do` itself, and F#'s grammar has no rule for a `do` without that end. We let it be missing, and read on. The same goes for `do!`, and for other tokens there, such as `then g()` or `= 3`.

**If the parser's rules find no other error in a file, we now report the first missing end,** at the token that comes instead. F# also reports one beside other errors, and a second one. We don't, and that's on purpose: those files are rejected anyway.

A loop inside the `do` can still hide the missing end, as in `do⏎ while a do g()⏎done`.

**This is a restart** of `claude/parked-do-block-has-an-end-2124`, which reported every missing end and took five rounds of review. Most of the findings were about how the new error got on with others. This one has had none yet.

Part of #2124. #2275 needs this first.

## Verification

- `nothing_follows_a_do_block_before_its_end` compares 48,575 files with F#: five kinds of `do` block in 14 places, with 69 kinds of next line at five columns. We accept what F# accepts, apart from two older gaps that the test names. There's at most one missing end, and F# has an error at that token or on a separator right before it.
- In 856,395 generated and real files, 2,925 invalid ones are no longer accepted, each with this one error. No tree changes, and every error that we reported before is still there.
- 13 lines leave `random_edits_recovery`, all broken files that we accepted.
