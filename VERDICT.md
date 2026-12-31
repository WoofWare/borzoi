**Verdict: narrow it.** I read code only and ran nothing.

**1. Common cause**
- Six of the ten findings in rounds 3–5 are about reading on after a misplaced directive: R3.2, R4.1, R4.2, R5.1, R5.3, and R3.3 in a milder form (text after a valid `#endif`).
- R3.4, R4.3 and R5.2 are one chain: the `conditional_directives` list, added for the grid, then its memory, then its API.
- R3.1 (nested condition errors) stands alone and is fixed.
- All the wrong readings concern only files F# rejects, because a misplaced directive is always an error. R4.3 costs memory on any file. R3.4 and R5.2 concern tests.

**2. Recommended claim**

"In an inactive branch, we read the directives F# reads, and after an error in a directive we continue in F#'s state. A misplaced `#else` or `#endif` takes its whole line, as on `main`, and we report only that it is misplaced."

Reading the rest of that line belongs to the mid-line change, which needs a check at every `#` anyway.

Don't also restore `main`'s state (inactive) after a duplicate `#else`. An indented ` #elseif V` followed by `#else` would then hide live code.

**3. What changes** (line counts estimated)

Goes, about 300 lines:
- `misplaced_on_line`, `directive_after_misplaced`, the check at `Token::Hash`, and the marker-start adjustment (~45).
- The `conditional_directives` API, its test and its FCS helper (~85). Use the existing `elif_directives()` to make `#elif` visible.
- The `LoneCarriageReturn` variant. Report it as `UnexpectedTokensAfterDirective` over the carriage return.
- The lazy line-end scanning in `line.rs`, with its counter and test (~100).
- The `two_directives` generator (~40).

Stays: `Conditionals`, the inactive-branch recogniser, skipping after a lone carriage return, FS1171 and its spans, nested condition errors, and the closed inactive-branch test.

Worse than `main`, only after a duplicate `#else`, because the next line is now active:
- `#else """` whose string closes on a later line can lose later declarations (R2.4).
- `#else #if U` or `#else (*c*) #if U` exposes the second branch's body.

Record both under #1335. Some grid rows this branch had fixed will return; I haven't counted them. Drop the R2.4 row from the declarations test.

**Tests for completeness**
- **Without FCS:** in random directive runs, add a space and arbitrary text (no line ending, not starting with `//`) after each misplaced `#else`/`#endif`. Tokens, errors, line mappings and `#elif` spans must match the run without the text, apart from the shift. This should fail on the current branch.
- **With FCS:** keep the random differential, leaving out runs where FCS itself reports a misplaced directive with text after it. After FCS's first failure, still require every error FCS reports; relax only the converse.

**Could each finding still happen?**
- **R4.1 (directive after a comment):** yes, as a recorded difference. It's the second loss above.
- **R4.2 (`#endif # 42 "mapped.fs"`):** partly. The mapping is still lost, as on `main`, but no stray tokens or extra parser error appear.
- **R4.3 (unused list):** no, the list is gone.
- **R5.1 (quadratic cloning):** not on one line. Many separate lines of `#endif` inside deep interpolation still clone each time, as on `main`. Moving the frames instead of cloning them is a separate small fix.
- **R5.2 (grids don't compile on the base):** no, provided the tests use only API that `main` has. The names I checked exist there.
- **R5.3 (hidden diagnostics):** the masking goes with the one-way check. The missing FS1163 for `#endif #if U` remains, as on `main`, until the mid-line change.

The branch's `directives/` sources and grid test match round 5's head, so its three findings are unfixed there. I removed my temporary refs.
