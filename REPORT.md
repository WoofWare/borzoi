# Directives after other code on their line (part of #1335 and #1322)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its first review.** Branch `claude/directives-in-a-line-1335`, one commit, `f02a85999`, on `main` at `e142fe14e`, which has #2453. It replaces `claude/directives-after-code-1335`, which was never reviewed. I ported that change by hand.

## What it fixes

F# rejects this file, and `main` accepts it:

```fsharp
let a = 1;; #endif
```

In active code, F# reads an `#if`, `#elif`, `#else` or `#endif` anywhere on a line. It reports that the directive should come first, and then follows it. We took it for code, so we also read lines that F# skips:

```fsharp
#if !DEBUG
let a = 1;; #else
let b = = 2
#endif
```

F# reads a `#line` there too, and has no error for it. So this file is valid, and `main` rejects it:

```fsharp
let a = 1 # 3 "a.fs"
let b = 2
```

At first I left `#line` out, as it has its own issue. But undoing that exception failed no test, and it kept valid files rejected. Without it there's less code, and one half of #1322 is done. The other half is `#!`.

The lexer already looked for `#nowarn` and `#warnon` when it met a `#` in active code. It now looks for all of these directives there.

**After a misplaced `#else` or `#endif`,** F# reads the rest of the line as code. #2453 skips it. Here it's the same check at every `#`, so reading it takes no code of its own: the directive just takes its word, and no longer the line.

**Time,** from round 5 of #2453: for each directive we copied the stack of open interpolated strings. We now hand it over instead, and look for the end of a line only once. I tried 16,000 open strings and 16,000 `#endif`s:

| | `main` | now |
|---|---|---|
| all on one line | 0.12 s | 0.09 s |
| each on its own line | 3.38 s | 0.12 s |

Our error now covers what F#'s does: the spaces before the directive too, except for an `#if` or `#elif` without a space after it.

**`names_in_conditions`** (#2517) is new on `main`. It lists every symbol that a parse can look up, and only looked at the start of each line. We now also read `x #if A`, so its own test in the server failed. It looks at every `#` now, in linear time, and that test passes.

## What it doesn't fix

All of these are in files that F# rejects, except the first:

1. **F# accepts `let a = 1 #light`,** and `#indent "on"` in the same place. We reject both, as `main` does. I found this through the subagent, and it's worth an issue.
2. `#!` after other code (#1322): F# rejects it, and we take it for a comment.
3. ` #elseX` in active code as one token, and so a directive right after such a word, as in `#ifa#endif` (#1335, as you asked).
4. A tab in the spaces before a directive after code: we report the tab, and F# doesn't.
5. After a directive that ends in a lone carriage return, a second directive on that line: we don't say that it should come first.

## How I know

**`directive_run_grid`** goes from 3,220 lines to 936. I compared it line by line with #2453's and with `main`'s, and no line is worse. None of the lines left has other tokens than F#'s.

**The random test** from #2453 now also draws lines with a directive after code, and lines of two directives with various things between them. It no longer leaves out runs with text after a misplaced directive. It compares the tokens, the `#elif`s, the verdict and every error that F# reports. I ran it once with 100,000 draws, and nothing differs.

**One test from #2453 goes:** `text_after_a_misplaced_directive_is_skipped`, as that's no longer what we do.

**197,640 files,** the same as for #2453:

| F# | `main` | now | #2453 | this branch |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,989 |
| rejects | accepts | rejects | 8,336 | 8,350 |
| rejects | rejects | accepts | 37 | 35 |

**Two tests changed.** `join_in_after_a_let_rhs_is_the_joins_in` and `the_known_raw_claim_witnesses_parse` had `#else` in the middle of a line, to get a `#` and an `else`. That's a directive now, so they say `# else`.

**`#line` after other code:** 7,938 made-up files, with 27 forms of it, right and wrong, in 42 places.

| F# | `main` | this branch | files |
|---|---|---|---|
| accepts | reads right | **anything else** | **0** |
| accepts | reads wrong | reads right | 1,265 |
| accepts | rejects | rejects | 69 |
| rejects | rejects | accepts | 213 |

- The 69 have a `#` right after an `open`, with nothing between them. The declaration loop rejects those (#2124).
- The 213 have an older fault: `main` accepts a smaller file with the same error for each kind. 133 have a line number over the limit, which we don't report on a line of its own either.

## The subagent

It had the code and the issues. It compared about 85,000 files with F#, among them 17,799 real files as they are or with `#line`s added, and small files with a directive at every byte.

- **No valid file that the parent reads right is read wrong.** No panic, no hang, and no error out of order.
- **Two kinds of invalid file are newly accepted.** In both, `main` accepts the same thing when the directive starts its line: a line number over the limit (`let a = 1 # 2147483648`), and a tab before a `# 9` on a line that starts with a `#`.
- **One kind of line is slower than on #2453.** For `#endif` with 32,000 tabs and `;`s after it, we now read those tabs. Our check for tabs takes quadratic time, and always has after any other text: 0.5 s here. I left it; it may be worth an issue.

**I fixed what else it found:** an input in `the_known_raw_claim_witnesses_parse` could no longer fail, because its `#else` is a directive now. An entry in `docs/fcs-divergences.md` and two comments were out of date.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,383 pass |
| `borzoi-cst`: all other tests | 4,387 pass |
| the server's tests of `names_in_conditions` and the symbol sets | 7 pass |
| all of the server's tests | 2,112 pass |
| `borzoi-cst`'s tests build over `main`'s parser, for `tools/cst-grid-base.sh` | yes |

These ran on `69e0bcab7`, the same commit on #2453 as it was before it landed. The rebase to `main` changes nothing in it, and adds one change to the generator's tests. On the pushed commit I ran formatting and Clippy for `borzoi-cst`, and the directive tests with #2106 on top.

`directive_run_grid` and `hash_in_interpolated_string_grid` move. The second loses 26 lines: valid files with a `# 1` after other code, which we now read. Ordinary tests hold both.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| reading a conditional directive after code | `directive_run_grid` and the random test |
| reading a `#line` there | the random test, `diff_ast_line_directive_after_code_is_trivia` and a unit test |
| no error for that `#line` | the same three |
| the error that it should come first | `directive_run_grid` and the random test |
| the spaces before it, in our error | both, and three unit tests |
| no such spaces for a bare `#if` or `#elif` | the random test |
| reading on after a misplaced directive | both, and the test of declarations after a bad directive |

## Left to CI

- The corpus sweeps of `cst`, `sema` and `lsp`. This change moves none of their manifests, as far as I can tell: the real files above gave the same errors and trees.
- The tests of `borzoi-sema`, the server, the generator and the printer.
- The project gate, and macOS.
