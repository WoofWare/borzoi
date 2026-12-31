# #2453: directives in an inactive branch, restarted

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**A restart, ready for its first review.** Branch `claude/inactive-branches-as-fsharp-2453`, one commit, `2ceeed2b7`, on `main` at `078e171f1`. It restarts `claude/glued-words-in-inactive-branches-2453` (parked as `claude/parked-…`), which took five rounds. **For the pull request's description:** it has to say this, by the rules in `CLAUDE.md`.

## The claim

In an inactive branch we read the directives that F# reads, and after an error in a directive we go on in F#'s state. F# accepts this file if `U` isn't defined, and `main` rejects it:

```fsharp
#if U
#endif!
#endif
```

An `#else` or `#endif` that doesn't belong where it is takes its whole line, as on `main`, and we report only that it's misplaced. What F# reads there instead is on #1335.

## What went, as the verdict says

- Reading on after a misplaced directive, with its flag and its check at every `#`.
- The list of conditional directives and its API. The tests see each `#elif` through the version check instead: at F# 10, F# reports every `#elif` that it reads.
- The extra error for a carriage return. It's now the error for extra text, over the carriage return.
- The lazy scan of the line's end, with its counter. `line.rs` is `main`'s again, but for the split between a directive and its extra text, and the rule for inactive branches.
- The lines of two directives in the random test.

I didn't go back to `main`'s state after a second `#else`, as you asked.

## The two tests

1. **Without F#:** `text_after_a_misplaced_directive_is_skipped`. Text after a misplaced word changes no token, error, line mapping or `#elif`. It passes in 20,000 cases, and fails on the old branch at once.
2. **With F#:** `we_read_random_runs_of_directives_as_fcs_does`. Every error that F# reports must be ours, also after its first failure. Only errors that we have and F# doesn't are allowed there. It leaves out runs with text after a misplaced directive. F# only names the first misplaced one, so after its first failure ours count for that too. At least three quarters of the runs must remain.

Both use only what `main`'s parser has. I checked that all of `borzoi-cst`'s tests build over it, as `tools/cst-grid-base.sh` needs.

## Against `main`

**`directive_run_grid`** goes from 3,541 lines to 3,220. Another 1,603 list fewer differences. **Seven list more,** all with `#else #if U` after an earlier `#else`: F# reads the `#if` and skips the next line, and we now read it.

**197,640 files:**

| F# | `main` | now | files |
|---|---|---|---|
| accepts | accepts | **rejects** | **0** |
| accepts | rejects | accepts | 1,985 |
| rejects | accepts | rejects | 8,336 |
| rejects | rejects | accepts | 37 |

These are the old branch's figures exactly. In all 37, F# rejects a carriage return without a line feed: in ordinary code, or after a `#nowarn` or `#warnon` (#2106).

**Files that get worse,** as you asked:

| set | files | worse than `main` | better |
|---|---|---|---|
| `directive_run_grid`, by what differs | all its cells | 7 | 1,924 |
| declarations that F# keeps, in 122,550 generated files | 122,550 | 345 | 5,780 |

F# rejects every one of the 345, and each loses a `let` or another declaration that `main` keeps:

- **302 have a carriage return without a line feed** after a directive, such as `#if U\rlet q = 1⏎#endif⏎let last = 1`. F# reports the carriage return, and goes on as active code. So do we now. But a carriage return doesn't start a line, so `let q` counts as indented, and the `let` after it comes with no separator. That's #2275. With its parser change on top, 172 of the 302 are right again. The rest have a third definition after such a `let`, which #2275 doesn't cover, or ` #elseX`.
- **43 have ` #elseX` or ` #endifX` in active code** (#1335). F# reads it as one token.

## The subagent

It had the code and the issue, and compared 191,483 files with F#, of which F# accepts 93,221. It also compared the places of the errors in 45,186 files, at three language versions.

- **No valid file that `main` reads right is read wrong,** and none about inactive branches is still wrong. 73 valid ones are wrong on `main` too, for other reasons.
- No panic, and no error out of order. **We're faster than `main` on nested `#if`s:** 0.18 s instead of 74 s for 100,000 of them.
- 54 invalid files are newly accepted. In each, `main` accepts a simpler file with the same error, such as a carriage return in ordinary code.
- 41 broken files lose a declaration that `main` keeps, and over 5,600 get one back. It reduced 17 of the 41. They're of two kinds: `#if !` (F# takes it as true, and we don't), and code after a second `#else`, which we now read as F# does.

**I corrected what it found in the text:** the commit message now says that FS1171 leaves out `#nowarn` and `#warnon` (#2106), and which errors make F# go on as active code. Two older comments named code that's gone or were too narrow.

It also notes one thing for the server: it drops a parser error that touches one of the preprocessor's. That can now include an error in a nested condition. It found no such case.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,381 pass |
| `borzoi-cst`: all other tests | 4,378 pass |
| the directive property tests, 200,000 cases each | pass |
| the directive tests and the version gate again | 90 pass |

The full run and the property tests were one step before the pushed commit. Since then I've only changed comments, one document and the closed test of inactive branches. The other rows are on the pushed commit.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| F#'s rules for words in an inactive branch | all four tests of `directive_run_grid`, and `bare_elif_is_not_gated` |
| skipping after a lone carriage return there | the closed test of inactive branches |
| going on as active code after an error | all four tests |
| FS1171 for a carriage return | three of them |
| errors in nested conditions | the random test, and `a_bad_condition_in_a_nested_branch_is_reported` |
| a misplaced directive takes its line | `directive_run_grid`'s manifest and the test without F# |

**The second had no test at first.** I've added two line starts with a carriage return to the closed test.

## `mid-line-directives`

It's rebuilt on top of this as `claude/directives-in-a-line-1335`, with the reading after a misplaced word and without the copying of open strings. Its checks aren't finished, so it isn't pushed yet, and gets a report of its own.

**It helps if #2275 lands before this,** as the count above shows. Neither needs the other.

## Left to CI

- The corpus sweeps. This change moves none of their manifests, as far as I know.
- The other crates' tests, the project gate, and macOS.
