# 2124g: end the step at a token that the layout filter hides

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**A restart, ready for its first review.** Branch `claude/hidden-tokens-end-a-step-2124`, one commit, `bae3d7aa2`, on top of #2275's `7b4d8fbd0`.

## What it does

F# rejects this file, and `main` accepts it:

```fsharp
[<A>]
type
T = int
```

F#'s layout filter hides some tokens from the parser: `)` and `}`, and `type` and `module`, which it passes on under other names. For its layout rules they're still tokens. We went on as if they weren't there, so we put no separator before the `T`. Now such a token ends the step, as in F#. And a closer that closes nothing is an ordinary token.

**The parser has a fix of its own.** In `let x = 1⏎) y`, we took the `y` for the body of the `let` and lost `x`. My old commit message said that the change to the filter needs this. It doesn't: the tokens are the same before and after. I kept both, as you asked on the 27th. If you'd rather have two branches, they come apart cleanly.

`recover_mismatched_closer_grid` and its three files are gone. The new stream test is `a_closer_of_another_kind_is_an_ordinary_token`: each opener with each wrong closer, and a `let` after it on the same line or the next.

## What the subagent and the search changed

The subagent compared about 6.2 million sources, and F# judged about 210,000 of them. **It found no valid file that's read wrong, no newly accepted invalid file, and no new panic or slowdown.** I fixed two things that it or the search found:

1. **A false sentence.** The message said that this accepts and rejects the same files as before. The file at the top shows that it doesn't.
2. **Lost `let`s.** We took the last `}` here for a stray one:

   ```fsharp
   [<A>] let y =
       { new I with member _.M = 1 } y
   ```

   A closer that closes a bracket of the `let` itself no longer counts. The new test is `recover_a_let_that_ends_at_a_closer_of_its_own_is_a_declaration`.

It also found a line that no test could cover. The rule is now in one place, `Filter::swallow`, which returns the step to take.

## The random search

46 minutes on new seeds, against #2275:

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 22,000,000 | 38,672 | 310 | 2,459 |
| composed programs | 6,600,000 | 334 | 4 | 87 |

Before the second fix, 320 composed programs were worse, out of as many.

**All 314 worse files are ones that F# rejects, and so do we before and after.** Each loses a declaration that F# keeps:

| files | our tokens | |
|---|---|---|
| 123 | were wrong, now F#'s | our parser isn't ready for them. In 92 there's a `namespace` after a closer or a `type`, as in `[⏎)⏎namespace P` (like #2263) |
| 175 | wrong before and after | mostly `type`, `module` or `namespace` with a bracket open around them, or a deeper line after a stray closer |
| 13 | were F#'s, now wrong | the same gaps, which this change now reaches |
| 3 | F#'s before and after | |

The subagent's sets show the same: of 30,000 edited files that changed, 77 lose something and 3,682 only gain. In one of its grids the two are closer, 235 and 368.

## Older gaps in the token stream

You asked which later branch covers these three:

| gap | covered by |
|---|---|
| `type` and `module` don't close the brackets open around them (`pushes.rs`) | `type-and-module-lines-2124m` |
| hiding a token doesn't update `last_real_was_atomic_end` | nothing: 2124f does it for relabelled keywords only |
| an unmatched end of an interpolated string opens no context (`interp_parens.rs`) | nothing |

**The last two are worth an issue.** I found no valid file that either one breaks. The subagent found two more gaps, both older than this branch:

- We put a separator before a `>]` that starts a line after a closer, as in `]⏎>]`. 2124e may cover it; I haven't checked.
- We put one after `let!` in `x let! a⏎b = do`, and F# doesn't.

It also saw that parsing takes time with the square of the size for many nested openers with wrong closers, such as `(]` repeated. #2275 does too.

## Checks

On the pushed commit:

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,374 pass |
| `borzoi-cst`: all other tests | 4,360 pass |
| the `recovery` sweep, whose manifest moves | 7 pass |

I ran the first three one step before the pushed commit. The `recovery` sweep then failed on one line of `composed_programs`: my first version of the parser's fix had removed it, and the narrower one doesn't. I put the line back as it is on `main`, and ran the two tests of that sweep that use composed programs again. Nothing else has changed since.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| the step ends at a hidden token | all three tests in `swallowed_tokens.rs` |
| a closer that closes nothing is an ordinary token | `a_closer_of_another_kind_is_an_ordinary_token` |
| a stray closer ends the `let` | `recover_a_let_that_a_stray_closer_ended_is_a_declaration` and two grids |
| a closer of the `let`'s own doesn't | `recover_a_let_that_ends_at_a_closer_of_its_own_is_a_declaration` |

## Moved manifest lines

480 lines leave `record_field_grid`, nine `module_recover_grid` and two `random_edits_recovery`. In each, a closer had turned a `let` into an expression. No line is new, and `composed_programs` no longer moves.

## Left to CI

- The tests of `borzoi-sema`, the server, the generator and the printer.
- All corpus sweeps except `recovery`, the project gate, and macOS.
