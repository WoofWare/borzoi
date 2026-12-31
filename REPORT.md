# #2453, first part: directives in an inactive branch

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its fourth review.** Branch `claude/glued-words-in-inactive-branches-2453`, one commit, `7c44bea96`, on `main` at `39acbb98b`.

## Since the independent review

**1. Errors in conditions.** We report a bad condition at any depth. The unit test that said F# doesn't is now `a_bad_condition_in_a_nested_branch_is_reported`.

I checked that this rejects no valid file: 29,995 random conditions in nested branches. F# accepts 11,623, and so do we. It rejects 18,372, and we now reject 17,958 of those. The other 414 have a form feed or a vertical tab in the condition, which we take for a space. `main` does that in active code too.

**2. The end of the line is a step of its own.** The rule for `#else` and `#endif` takes the word, the spaces and a comment. We look at the rest of the line only if the directive belongs there. A line of 8,000 repeated words now takes under 0.15 s. `a_line_of_misplaced_directives_is_scanned_once` counts the bytes that we look at.

**3. One FS1171 for each directive,** which follows from 2. For `#endif X` and a carriage return, F# also reports the carriage return itself as an unexpected character. We don't, as in all ordinary code.

**4. The random test,** `we_read_random_runs_of_directives_as_fcs_does`: 10,000 draws of one to five lines from a fixed seed, with the missing `#endif`s added. It compares F#'s list of directives, the verdict, the tokens, and the errors in both directions up to F#'s first failure. It takes about 15 seconds. In half of the draws no line has a mistake, because F# would otherwise reject nearly all of them.

The list also goes into the grid for inactive branches, so that one now sees an `#elif` that we miss. To get our side of the list, I added `FullTriviaDriver::conditional_directives`, which is public.

**Each fix has a test that fails without it.** I undid them one at a time:

| undone | what fails |
|---|---|
| nested conditions | the unit test and the random test |
| one FS1171 | `extra_text_before_a_lone_carriage_return_is_one_error` and the random test |
| the end of the line | `a_line_of_misplaced_directives_is_scanned_once` |
| (missing an `#elif` with a tab) | the random test and the inactive-branch grid |

## The figures

197,640 files, the same as before:

| F# | `main` | now | last time | this time |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,985 |
| rejects | accepts | rejects | 7,983 | **8,336** |
| rejects | rejects | accepts | 126 | **37** |

All 37 have a carriage return without a line feed: in ordinary code, or after a `#nowarn` or `#warnon` (#2106).

**Declarations,** 122,550 files, nearly all broken: 5,815 get one back and 369 lose one, as last time. 334 of the losses have a carriage return, and 35 have ` #elseX` or ` #endifX` in active code. `directive_run_grid` stays at 1,927 lines.

## The subagent

It had the code and the issue, and compared 368,858 files with F#. It found no valid file newly rejected, no wrong FS1171, no error out of order and no panic. Its other results:

- **Three comments weren't true,** and I corrected them. One matters: the unit tests' reference walks don't check that directives are read right, as they use the driver's own state. Only the comparisons with F# do.
- `#endif # 3`: F# applies the line mapping, and we report an error at the second `#`. F# rejects the file too.
- 766 invalid files are newly accepted. In nearly all, a carriage return from its generator is what F# rejects, and `main` accepts smaller files with the same errors.

## Where it's still weak

1. ` #elseX` and ` #endifX` in active code (#1335).
2. A condition that doesn't parse can be true in F#, such as `!`. For us it's always false.
3. A carriage return in ordinary code. F# rejects it, and we don't.
4. A form feed or a vertical tab in a condition, see above. I found no issue for it.

Directives after other code on their line are no longer on this list: they are a branch of their own on top of this one, `claude/directives-after-code-1335`.

## Checks

On the pushed commit:

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,378 pass |
| `borzoi-cst`: all other tests, with `directive_run_grid` | 4,352 pass |
| the directive property tests, 200,000 cases each | pass |
| `borzoi` (the server) | 2,094 pass |
| the generator, the printer and the oracle harness | 376 pass |

The change moves one manifest, `directive_run_grid`, and an ordinary test holds it.

## Left to CI

- **The corpus sweeps.** `borzoi-cst`'s passed on the version before this one, but not on this commit. My runs were cut off twice: by a two-hour limit, and by a machine short of memory. In the second, one sweep failed because F# took over 120 seconds on its largest file. The sweeps that had finished before those cuts passed.
- `borzoi-sema`'s tests, the sweeps of `sema` and `lsp`, and the project gate.
- macOS.
