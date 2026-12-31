# #2453, first part: directives in an inactive branch

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its third review.** Branch `claude/glued-words-in-inactive-branches-2453`, one commit, `c036edb9e`, on `main` at `9dddaa8f7`.

## The four findings

I checked each with F#, and each was right.

**1. The carriage return.** We report FS1171 over it, after `#if`, `#elif`, `#else` and `#endif`, in active and inactive branches. `#nowarn` and `#warnon` stay with #2106. The 846 newly accepted files are now **126**.

**2. The order of the errors.** Settled by deciding first whether the directive belongs where it is. If it doesn't, that's the only error, as in F#. So the two errors never come together. A new property, `errors_are_in_source_order`, checks files made of wrong directives. The hostile-source sweep checks it too.

**3. The property in `line.rs`.** It now says that the error for extra text covers that text up to the end of the line, and that any other error starts where the directive does. `the_error_for_extra_text_covers_only_that_text` has fixed cases, `#else!` among them. The old property was wrong for `#else!`, so a run with enough cases would have failed.

**4. The text after a misplaced word.** This was easy with the new state, and I did it. If an `#else` or `#endif` is itself an error, we take only the word and read on from there. In your example the quotes are one string, and `z` stays.

F# can find another directive in that text (`#endif #else`, `#else #if U`), so we look for one there too. Without that, 76 lines of the grid would have got worse than on `main`.

**It settles the seven grid lines, and much more.** F# does the same for an `#else` or `#endif` with no `#if` at all, which is most of the grid. No line is worse than on `main` now:

| `directive_run_grid`'s list | lines |
|---|---|
| on `main` | 3,541 |
| last time | 3,334 |
| **now** | **1,927** |

1,208 of the lines that are left list fewer differences than on `main`. In no cell do we now disagree with F# about whether the file is valid.

## The figures

Same files as before.

**Verdicts,** 197,640 files:

| F# | `main` | now | last time | this time |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,985 |
| rejects | accepts | rejects | 3,774 | **7,983** |
| rejects | rejects | accepts | 846 | **126** |

Of the 126, 88 have a bad condition in an inactive `#if` or `#elif`, 11 have a `#nowarn` or `#warnon` that ends in a carriage return (#2106), and 27 have a carriage return in ordinary code or a directive after one.

**Declarations,** 111,414 random files, nearly all broken:

| | last time | this time |
|---|---|---|
| files that get one back | 3,844 | 3,879 |
| files that lose one | 345 | 369 |
| … with a carriage return without a line feed | 302 | 326 |
| … with a word like `#elseX` | 43 | 43 |

On the grid of 11,136 files with no carriage returns, none is lost and 1,936 get one back.

**Declarations that we show and F# doesn't,** in 15,000 of the broken files: 10,063 files on `main`, and 5,651 now.

## The property tests

With `PROPTEST_CASES=200000`, all 318 unit tests of the lexer and the directives pass, the new ones among them. The 252 tests of the directives also pass with 1,000,000 cases per property.

## Where it's still weak

In the order in which I'd look:

1. **A directive after other code on its line,** such as `x #endif`. F# reads it as a directive and reports that it should come first. We read it as code, as `main` does, except right after a misplaced word. I compared F#'s tokens with ours in 38,880 files with something after a misplaced word: 9 differ, and all 9 have this. It's the likeliest place for another finding.
2. **` #elseX` and ` #endifX` in active code** (#1335). `main` misreads them, and so do we. All 43 losses without a carriage return contain one.
3. **After a carriage return, our parser can lose a later `let`.** That's #2275, not the lexer. Last time, #2275's change took the 345 down to 173. I didn't repeat that.
4. **A bad condition after a `!`.** F# takes `#if !(` as true, and we take it as false, as `main` does. We also don't report a bad condition in a nested `#if`.
5. **The unit tests' reference walks use the same step as the lexer** (`Conditionals::read`). So they check that the lexer uses it consistently, and not that it's right. Only the comparisons with F# do that: the grids, and the searches in this report, which aren't in the repository.

## The rules

In an inactive branch, F#'s lexer has a rule for each directive, and one that skips a word (a run of anything but spaces and line endings). The longest match wins:

| line | F# in an inactive branch | `main` |
|---|---|---|
| `#endif!`, `#endif(* c *)`, `#endif<TAB>X`, `<TAB>#endif!` | text | an `#endif`, with an error |
| `#endif X`, ` #endif!` | an `#endif` with extra text (FS1171) | the same, but with no error if it's nested |
| ` #endifX`, ` #endif5` | the same, FS1171 | text |
| `#endifX`, `#if(U)`, `#if` alone | text | text |
| `#elif(U)`, `#elif` alone | text | an error |

`#else` follows `#endif`. The state that we keep is F#'s: the `#if`s that it has entered, and the nested ones that it only counts while it skips.

## Collision with #1335

`claude/else-endif-outcomes-1335` changes the same functions, and conflicts in the same three files. **This branch now does most of its work:** the text after a misplaced `#else` or `#endif`, the place of the errors, and going back to active code. What's left of #1335 is point 2 above, and taking the exclusion out of `parser_diff_glued_ident_suffix_grid`, which I haven't tried. I'd close that branch and start again from this one.

#2106 has less left too: only `#nowarn` and `#warnon`.

## Tests

- `we_find_the_same_directives_as_fcs_in_an_inactive_branch`: 17,600 sources. The verdict, the tokens and the errors' places are F#'s, except that F# puts the error for an `#if` that is never closed on the last directive that it skipped, and we put it on the `#if`.
- `we_find_the_same_declarations_as_fcs_after_a_bad_directive`: nine broken files, with the examples of both reviews that our parser can read. It now checks the FS1171 errors and the verdict as well.
- `bare_elif_is_not_gated` wanted an error for a bare `#elif` in an inactive branch, where F# has none. It asks F# now.
- `check_no_errors_on_balanced_sources` leaves out files with a carriage return without a line feed. F# reports errors in those.

## Checks

On the commit that I pushed, all of these pass:

| check | result |
|---|---|
| `cargo fmt --check`, workspace clippy (all targets, all features), clippy on `borzoi-cst` alone, docs | no warnings |
| `borzoi-cst` unit tests | 1,376 passed |
| `borzoi-cst` integration tests | 4,347 passed |
| `borzoi-generator`, `borzoi-print`, `borzoi-oracle-harness` | 376 passed |
| `corpus-sweeps.sh cst` | 25 passed |

`main` gained two commits, #2449 and #2458, so I rebased. There were no conflicts, and the change is identical. I ran three things only before the rebase, on `7fcb15a3a`: the tests of `borzoi` (2,094 passed), the runs of the property tests with more cases, and the comparisons with F# under "The figures".

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), the tests of `borzoi-sema`, and anything on macOS.
- No subagent this time, as you asked.
