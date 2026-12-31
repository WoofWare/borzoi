# Directives after other code on their line (part of #1335 and #1322)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its first review.** Branch `claude/directives-after-code-1335`, one commit, `e75a4a5ee`, on top of #2453's `7c44bea96`.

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

The lexer already looked for `#nowarn` and `#warnon` when it met a `#` in active code. It now looks for all of these directives there. The special case for a directive after a misplaced `#else` or `#endif` is gone, as this covers it.

Our error now covers what F#'s does: the spaces before the directive too, except for an `#if` or `#elif` without a space after it.

## What it doesn't fix

All of these are in files that F# rejects, except the first:

1. **F# accepts `let a = 1 #light`,** and `#indent "on"` in the same place. We reject both, as `main` does. I found this through the subagent, and it's worth an issue.
2. `#!` after other code (#1322): F# rejects it, and we take it for a comment.
3. ` #elseX` in active code as one token, and so a directive right after such a word, as in `#ifa#endif` (#1335, as you asked).
4. A tab in the spaces before a directive after code: we report the tab, and F# doesn't.
5. After a directive that ends in a lone carriage return, a second directive on that line: we don't say that it should come first.

## How I know

**`directive_run_grid`** goes from 1,927 lines to 936. I compared it line by line with #2453's and with `main`'s, and no line is worse. None of the lines left has other tokens than F#'s.

**The random test** from #2453 now also draws lines with a directive after code. It compares F#'s list of directives, the verdict, the tokens and the errors.

**197,640 files,** the same as for #2453:

| F# | `main` | now | #2453 | this branch |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,989 |
| rejects | accepts | rejects | 8,336 | 8,350 |
| rejects | rejects | accepts | 37 | 35 |

Declarations in broken files are as in #2453's report.

**One test changed.** `join_in_after_a_let_rhs_is_the_joins_in` had `#else` in the middle of a line, to get a `#` and an `else`. That's a directive now, so it says `# else`.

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

It saw the branch before I added `#line`. It had the code and the issue. It compared about 220,000 made-up files with F#, and 188,790 real ones with `main`. I repeated the second comparison with `#line` included, on 188,810 files.

- No valid file is newly rejected, and no invalid file is newly accepted.
- The real files give the same errors and trees as on `main`.
- It found numbers 1, 4 and 5 above, and `#ifa#endif` in number 3.
- It also found three older differences, all in files that F# rejects: a tab error for `\t#if;`, and how `#r#endif` and `é#:` are read.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,377 pass |
| the directive property tests, 200,000 cases each | pass |
| `borzoi-cst`: all other tests | 4,352 pass, 1 failed |
| the directive tests, the failed one and the `let` tests again | 322 pass |

I ran all the other tests one step before the pushed commit. The failure was `hash_in_interpolated_string_grid`: it pinned 26 valid files with a `# 1` as rejected, and we now read them. Since then I've only changed that manifest, comments, and one unit test's domain: it had left out every `#line` after other code, and now it doesn't.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| reading a conditional directive after code | `directive_run_grid` and the random test |
| reading a `#line` there | the random test and `diff_ast_line_directive_after_code_is_trivia` |
| no error for that `#line` | the same two |
| the error that it should come first | `directive_run_grid` and the random test |
| the spaces before it, in our error | both, and three unit tests |
| no such spaces for a bare `#if` or `#elif` | the random test |

## Left to CI

- The corpus sweeps of `cst`, `sema` and `lsp`. This change moves none of their manifests, as far as I can tell: the real files above gave the same errors and trees.
- The tests of `borzoi-sema`, the server, the generator and the printer.
- The project gate, and macOS.
