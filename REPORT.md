# #2453, first part: directives in an inactive branch

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its fifth review.** Branch `claude/glued-words-in-inactive-branches-2453`, one commit, `0bb706f02`, on `main` at `39acbb98b`.

## Since the fourth review

**1 and 2. After a misplaced `#else` or `#endif`,** we now look for a directive at each `#` on the rest of the line. It's the function that reads the start of a line, and what it finds is treated the same way, line mappings included. `#nowarn` and `#warnon` keep their own handler. It took one flag in place of the old position, and about 20 lines.

**3. The list of directives** is only kept if you ask for it, with `FullTriviaDriver::with_conditional_directives`. The test does, and nothing else.

**The random test's words** now include comments and line mappings. It also draws lines of two directives, with spaces, a comment, code, a string or a `#` between them. Before the fix, it failed. **Run once with ten times the draws, 100,000, it finds no difference from F#.** `BORZOI_DIRECTIVE_DRAWS` sets the number.

| undone | what fails |
|---|---|
| looking further along the line | the random test |
| line mappings there | the random test |
| the list only on request | `directives_are_listed_only_on_request` |

One thing in the test is looser: once F#'s parser has failed, it no longer says that an `#if` is open, so the test doesn't compare that error then.

**Please hold the review of `mid-line-directives`.** It already had 1 and 2, as it looks at every `#` in active code. But the two change the same lines, so I've put it on top of this commit. The new version goes up when its tests have run, within about an hour.

## The figures

197,640 files, the same as before. These are unchanged since round 4:

| F# | `main` | now | round 3 | rounds 4 and 5 |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,985 |
| rejects | accepts | rejects | 7,983 | **8,336** |
| rejects | rejects | accepts | 126 | **37** |

All 37 have a carriage return without a line feed: in ordinary code, or after a `#nowarn` or `#warnon` (#2106).

**Declarations,** 122,550 files, nearly all broken: 5,815 get one back and 369 lose one. That's from round 4, and I didn't run it again. 334 of the losses have a carriage return, and 35 have ` #elseX` or ` #endifX` in active code. `directive_run_grid` stays at 1,927 lines.

## The subagent

It saw the version of round 4, and compared 368,858 files with F#. It found no valid file newly rejected, no wrong FS1171, no error out of order and no panic. It had also seen that `#endif # 3` loses its line mapping. I listed that instead of fixing it, and your second finding is the same thing. This round's change had no subagent of its own: the 100,000 random draws are the check on it.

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
| `borzoi-cst`: unit tests | 1,379 pass |
| `borzoi-cst`: all other tests, with `directive_run_grid` | 4,352 pass |
| the directive property tests, 200,000 cases each | pass |

The change moves one manifest, `directive_run_grid`, and an ordinary test holds it.

## Left to CI

- The corpus sweeps, and the tests of the other crates. The server, the generator and the printer passed with round 4's version.
- The project gate, and macOS.
