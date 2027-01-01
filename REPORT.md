# Directives after other code on their line (part of #1335 and #1322)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its fourth review.** Branch `claude/directives-in-a-line-1335`, one commit, `45101404e`, on `main` at `8be0529e9`. It merges cleanly with `3605cf154`, the newest, but I haven't tested the two together.

## Since the third review

**`#if !U #if V`** is now false, as in F#. I took what ends a condition from `pplex.fsl`, rule by rule:

| rule | what it is | for us before | now |
|---|---|---|---|
| `#if`, `#elif`, with or without a space after it, so `#iffy` too | a token, which can only come first | a character that it doesn't know | a token |
| a name, `!`, `&&`, `\|\|`, `(`, `)` | tokens | the same | |
| a space or a tab | nothing | the same | |
| `//` | the end | the same | |
| `(*` | the end, with an error | the same | |
| anything else, so `#else`, `#endif` and a bare `#` too | the end, with an error | the same | |
| the end of the line | the end | the same | |

So `#if` and `#elif` were the only rule that we had wrong. The change is one token in the lexer for conditions, and the line that you commented on is as it was.

**The closed test has an ending for each rule now:** 12 kinds of token and 20 kinds of end, straight after the condition and after a space. They come after every condition of up to three tokens, in both places. With the four-token conditions from before, that's 43,520 files. No condition is true for us and false for F#, and where a condition is right up to its end, we have F#'s value. The random test also draws `#if`, `#elif`, `#else` and `#iffy` after a condition.

Without the token, 20 files fail. **If the next review finds another wrong value, I'll take the rule out,** as you say, and a broken condition is false again.

## Since the second review

**A condition with a comment after it.** We took it for false at the start of a line too: it's the same line of code, so I fixed both. I asked F# for the value of all 12,440 conditions of up to five tokens. It has two rules:

1. **A comment, or a character that it doesn't know, ends the condition,** and F# uses what comes before. That's your file, and we now do the same. The server's list of symbols (`names_in_conditions`) includes those names too.
2. **If the tokens don't make a condition,** F#'s parser puts in a false name for the piece that it lacks. So `#if !` is true for F#, and so is `#if ! && U`. That comes from the recovery rules of its grammar, and isn't the same code. **We still take those for false.** It's in the list of what this doesn't fix, and in `docs/fcs-divergences.md`.

**The random test** now adds something that isn't allowed after a condition: a comment, a bad character, a second word, a closing bracket, a string or another directive, at the start of a line and after code. It compares tokens as well, and so which declarations stay. 60,000 draws have no difference.

**A new closed test,** `we_give_a_broken_condition_the_value_that_fcs_does`, has every condition of up to four tokens, with four endings, in both places: 12,440 files. Wherever a condition is right up to the mistake, we keep the same `let` as F#. It also counts the 1,264 files that only the second rule makes true.

Without the fix, both tests fail. Without the names in the list, the server's test fails. A file changes only if it has such a mistake, and F# rejects all of those, so no valid file can change.

## Since the first review

- **A line number over the limit** is now reported, at the start of a line and after code. `we_take_the_same_line_numbers_as_fcs` has 3,120 files for it. That also closes a gap that #2152 had listed on `main`.
- **`names_in_conditions`** only asks at `#if` and `#elif`. `a_line_of_directives_is_read_in_linear_time` counts the bytes read.
- **`#light` after code** is #1865.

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

1. **F# accepts `let a = 1 #light`,** and `#indent "on"` in the same place. We reject both, as `main` does (#1865).
2. `#!` after other code (#1322): F# rejects it, and we take it for a comment.
3. ` #elseX` in active code as one token, and so a directive right after such a word, as in `#ifa#endif` (#1335, as you asked).
4. A tab in the spaces before a directive after code: we report the tab, and F# doesn't.
5. After a directive that ends in a lone carriage return, a second directive on that line: we don't say that it should come first.
6. A condition that lacks a piece, such as `#if !`: F# takes some of those for true, and we take all of them for false.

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
- The 213 have an older fault: `main` accepts a smaller file with the same error for each kind. 133 have a line number over the limit, and we report that now. I haven't run this table again since the first review, so it still counts them.

## The subagent

It had the code and the issues. It compared about 85,000 files with F#, among them 17,799 real files as they are or with `#line`s added, and small files with a directive at every byte.

- **No valid file that the parent reads right is read wrong.** No panic, no hang, and no error out of order.
- **One kind of invalid file is newly accepted:** a tab before a `# 9` on a line that starts with a `#`. `main` accepts the tab there when a plain line end follows it. It had also found the line numbers over the limit, which are fixed now.
- **One kind of line is slower than on #2453.** For `#endif` with 32,000 tabs and `;`s after it, we now read those tabs. Our check for tabs takes quadratic time, and always has after any other text: 0.5 s here. I left it; it may be worth an issue.

**I fixed what else it found:** an input in `the_known_raw_claim_witnesses_parse` could no longer fail, because its `#else` is a directive now. An entry in `docs/fcs-divergences.md` and two comments were out of date.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,388 pass |
| every test with "directive" in its name, the random one with 60,000 draws | 50 pass |
| `borzoi-cst`: all tests but the unit tests | 4,394 pass |
| the server's tests of `names_in_conditions` and the symbol sets | 7 pass |

All of the server's tests, 2,112, last passed on `69e0bcab7`, before the first review.

`directive_run_grid` and `hash_in_interpolated_string_grid` move. The second loses 26 lines: valid files with a `# 1` after other code, which we now read. Ordinary tests hold both.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| `#if` and `#elif` are tokens in a condition | `we_give_a_broken_condition_the_value_that_fcs_does` and a unit test |
| using what comes before a mistake in a condition | `we_give_a_broken_condition_the_value_that_fcs_does` and the random test |
| the error for a line number over the limit | `we_take_the_same_line_numbers_as_fcs` and the random test |
| looking only at `#if` and `#elif` | `a_line_of_directives_is_read_in_linear_time` |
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

## PR text

TITLE: Read a directive after other code on its line (part of #1335 and #1322)

F# rejects this file, and we accepted it:

```fsharp
let a = 1;; #endif
```

In active code, F# reads an `#if`, `#elif`, `#else` or `#endif` anywhere on a line. It reports that the directive should come first, and then follows it. We took it for code. So in the file below we also read the broken line, which F# skips:

```fsharp
#if !DEBUG
let a = 1;; #else
let b = = 2
#endif
```

F# reads a `#line` there too, and has no error for it. So this file is valid, and we rejected it:

```fsharp
let a = 1 # 3 "a.fs"
let b = 2
```

We now look for all of these directives at each `#` in active code, as we already did for `#nowarn` and `#warnon`.

This also fixes two things at the start of a line:

- F# rejects a line number over 2147483647, and goes on as if it were zero. We now report it.
- F# ends a condition at a comment or a character that it doesn't know, and uses what comes before. So `#if !DEBUG (* c *)` is true if `DEBUG` isn't defined. We took it for false.

### What this doesn't fix

- `#light` after other code, which F# accepts and we reject (#1865)
- `#!` after other code (#1322)
- ` #elseX` in active code, and a directive right after such a word (#1335)
- F# takes some broken conditions for true, such as `#if !`. We take them for false.
- F# reports no tab in the spaces before a directive, and we still do.

## Verification

- `directive_run_grid`, every short run of directive lines, goes from 3,220 differences to 936, and no line gets worse. None of those left has other tokens than F#'s.
- `we_give_a_broken_condition_the_value_that_fcs_does` compares 43,520 files with F#: every condition of up to three tokens, with an ending for each rule of F#'s lexer for conditions. We take none for true that F# takes for false.
- Random runs of directives have the same tokens, errors and verdict as in F#: 60,000 draws, with mistakes in the directives.
- 197,640 generated files: no valid one is newly rejected. I measured that before the last three reviews, and the changes since then only affect files that F# rejects.
- 26 lines leave `hash_in_interpolated_string_grid`: valid files with a `# 1` after other code, which we rejected.
