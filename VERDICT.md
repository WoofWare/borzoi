**Verdict: park the branch and restart from `main` with a narrower claim.** CLAUDE.md asks for this at round 5. I read code only and ran nothing.

**1. What the findings share**
- Only round 3's `do ()⏎  type⏎U = int` was about accepting or rejecting a file. Rounds 1, 2 and 4 also had test findings.
- The other product findings concern where the new error sits, or how it coexists with others: duplicates (2), a false extra error (3), a lost error of `main` (4), a hidden second end (5).
- Rounds 4 and 5 both hit machinery added to fix round 2's duplicate.

**2. Smallest claim**

"If the parser's productions find no other error in a file, a missing `do` end is reported, once, at the first place." It declines missing ends beside other errors, and all but the first.

- `error_list.rs`: delete `before_token`, the two-field `ErrorMark`, `added_or_missing_since`, `says_only_unexpected`, the filter in `into_vec`, and their test. Add `missing_end: Option<ParseError>`, set with `get_or_insert`. `into_vec` returns it only if `list` is empty.
- Decide there, not on the final list in `mod.rs`. Otherwise a language-version error would hide the missing end.
- `expr_atom.rs`: `finish_do_block` loses its `before` parameter, both `error_mark()` calls and the `runs_to_end_of_file` arm. An unfinished string or comment should already be in `list` as a "lex error".
- Keep `next_token_span` in `cursor.rs`. It catches `type⏎U = int`.

**3. Defects like round 5's**
- **Round 5's file:** it gets one error, at the first colon. That's now the stated claim, and the file is still rejected.
- **Newly accepted files:** none compared with this branch, if the lex-error point holds. Each missing end this branch suppresses has another error beside it. So 2275 keeps its protection, and the 13 manifest lines should still go.
- **Lost errors of `main`:** none. Its list is never filtered. This branch does drop some "unexpected token" errors.
- **Valid code:** the only risk is a false missing end, the same as now. F#'s grammar requires that token, so it needs a layout-filter mismatch or a swallowed token before the end.
- **Cost:** someone fixing another error may only then see this one.
- **Still accepted wrongly:** `do⏎ while a do g()⏎done`, as now.

**4. The test**

Assert outright, over the existing grid:
- We accept exactly what FCS accepts. `older_gap` excuses only that check.
- There is at most one missing-end error. FCS has an error at that token or just before it, and the token never starts an unfinished string or comment. If that last check fails, restore the `runs_to_end_of_file` arm.

Add:
- round 5's source, expecting one error at the first colon;
- a unit test of `ParseErrors`: with any other error, including an in-place one, the list comes back unchanged; with none, the first missing end does.

Drop `between`, `columns_between`, `ends_all`, `has_the_end` and `is_general`. Round 2's worry about a vacuous test is then covered by acceptance: where the missing end is the only error, losing it makes us accept the file.

**5. Size and next steps**
- About 55 added product lines with comments (35 of code), against 96 (64) now.
- Reuse `next_token_span`, the rest of `finish_do_block`, the grid and the `boundaries.tsv` row.
- File one issue for missing ends beside other errors and second missing ends, and one for the loop case.
- State the claim in the doc comment and pull request, so a reviewer doesn't read the single report as an oversight. Name the parked branch and its five rounds.
- Rebase `claude/raw-let-is-no-body-2275` onto the new branch and regenerate its manifests, because error positions feed the recovery grading.
