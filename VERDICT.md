# Design review of 2231-panic

**Verdict.** The fifth finding is real: the branch takes quadratic time on that input, and its base takes linear time. The findings of rounds 3 (the product one), 4 and 5 all come from one place, which the issue doesn't need: reading on inside the type, to recover an `inherit` or `interface` that stands after attributes and a bad character. I recommend landing a narrower claim that deletes that recovery and ends the type's member block at the bad character. I tried it. It has no panics on the inputs below, it keeps the rest of the file, and the fifth round's input is linear again. It changes the same files relative to the base as the branch does, and no others. It won't make every malformed input linear, because the base already has a quadratic look-ahead over unclosed `[<`. That is a separate change.

"Base" is 0bd00bc, "branch" is 3d35aa7, and "narrower" is my edit. Line numbers are the branch's.

## 1. Is the fifth finding real?

Yes. I linked a small program against `borzoi-cst`, built in release mode without the crate's test-only features. It took the best of 7 parses for each size. The machine was busy, so read the growth and not the last digit.

Milliseconds, for `type T() =` and then N copies of the line:

| repeated line | version | 1,000 | 2,000 | 4,000 | 8,000 |
|---|---|---|---|---|---|
| `[< \ [< inherit B` | base | 2.1 | 4.2 | 7.9 | 17 |
| | branch | 14 | 53 | 206 | 781 |
| | narrower | 1.8 | 3.5 | 7.1 | 15 |
| `[< \ [< member _.M = 1` | base | 4.0 | 7.7 | 17 | 34 |
| | branch | 23 | 87 | 337 | 1,259 |
| | narrower | 3.4 | 7.2 | 15 | 31 |

At 4,000 lines the branch is about 26 times slower than the base, and its time goes up about fourfold for each doubling. The base is fast here for a bad reason: it throws away the rest of the file at the first line.

**The base already has quadratic inputs of this kind**, and the first three below hold no bad character:

| repeated text, on the base | 1,000 | 2,000 | 4,000 | 8,000 |
|---|---|---|---|---|
| `type T with⏎ [<⏎let x = 1` | 26 | 96 | 373 | 1,474 |
| `type T =⏎    { F : int }⏎    [<⏎let x = 1` | 40 | 151 | 551 | 1,962 |
| `abstract [<` in one type | 7 | 28 | 110 | 438 |
| `[<A>]`, N times `\ [<A>]`, then `member _.M = 1` | 9 | 36 | 138 | 563 |

In the first two, the time goes on looking for a `>]` that isn't there. `classify_object_model_item_from_raw` (`decls_member.rs:195`) skips an attribute list by scanning for the next `>]`, with no bound. I checked this by adding a closed `[<A>]` after each copy, and the time became linear (2.8 to 23 ms).

So the finding is a regression on its input, but the cause is an old weakness that the branch reaches in a new way.

## 2. What the rounds have in common

Nearly every finding goes back to one decision: what to do in the arm of `parse_member_block_items` for attributes before an item that can't have them (`decls_member.rs:589-646`), when a bad character comes next.

| Round | Finding | Comes from |
|---|---|---|
| 1 | each bad character becomes an `inherit`; quadratic | that arm: it stops the drain, then still parses the item found past the character |
| 2 | stale manifest; weak timing test | tests added to answer round 1 |
| 3 | the same phantom `inherit` by another route; quadratic | that arm |
| 3 | the timing test doesn't compile against the base | tests added to answer round 1 |
| 4 | bad characters taken without an error | the loop added to that arm for round 3 (lines 604-627) |
| 5 | quadratic over unclosed lists | the same loop, through its `continue` |

The underlying problem is that the classifier looks past lexer errors, while the cursor stands on one. The arm tries to reconcile the two and carry on inside the type. Each fix moves the cursor a little and classifies again, and so exposes the next consequence. No finding was about `bump_approved_keyword` or its seven uses.

**The loop isn't needed for the issue.** The issue asks for no panic. Keeping the rest of the file is enough to remove the release-build panic. Reading `inherit B()` as a member after `[<A>] \` is better recovery, which is a different goal.

## 3. The smallest claim worth landing

> No character that starts no token makes the parser panic or drop the rest of the file. Where one follows attributes and the parser finds no member there that can carry them, the type's members end at that character, and parsing goes on after the type.

**Goes**
- The recovery loop and its comment, `decls_member.rs:604-627`.
- The test `bad_characters_after_attributes_are_no_items`, which asserts that recovery.
- The paragraph of the commit message that says the item is read at its keyword.

**Stays**
- `next_lexer_error_span` and `bump_approved_keyword` in `cursor.rs`, and the seven uses of the latter. These fix the debug-assertion panics, including the issue's second example.
- The other three tests of `lexer_error_before_keyword_grid`, the eight new witnesses in `parser_panic_sweep`, and the six new fills in `layout_perturbation_sweep`.

**What it gives up.** In `type T() =⏎    [<A>] \ inherit B()⏎    member _.M = 1`, both the `inherit` and the later `member` become error tokens. The next top-level declaration is kept. The base lost everything to the end of the file here, so this is still better than the base, but worse than the branch.

I counted the declarations in the implementation files where the two versions' trees differ:

| | grid (386 files) | damaged snippets (2,763 files) |
|---|---|---|
| members | 32 on the branch, 0 narrower | 194 in both |
| `inherit` | 8, 0 | 0 in both |
| `interface` | 8, 0 | 67, 61 |
| abstract slots | 0 in both | 105, 102 |
| top-level `let` | 394 in both | 271 in both |
| types | 400 in both, but 6 files have fewer and 6 have more | 2,640 in both |

The six files with fewer types are of the form ``type T with⏎ [<⏎…`⏎and U = int``. I didn't look into the six with more.

**How tests hold it**
- The existing grid and sweeps hold "no panic, no lost text".
- `a_bad_character_after_a_broken_attribute_does_not_end_the_file` holds "the rest is kept".
- Replace the deleted test with one over the same runs of bad characters. It asserts that there is no `INHERIT_MEMBER` or `INTERFACE_IMPL`, that `let after` is kept, and that every bad character lies inside a reported error. I wrote this and it passes.
- For round 5's input, no clock is needed. Assert that N lines of `[< \ [< inherit B` give exactly one `ATTRIBUTE_LIST`. I measured 1 for both 3 and 50 lines, against 6 and 100 on the branch. I haven't written this as a test.

**What the description must not claim: linear time.** The issue's own file, repeated, is still quadratic in the narrower version (14, 53, 196 and 777 ms), as on the branch. The base panics on it. The same text without the bad character is equally slow on the base.

**A separate change, not a condition for this one.** Bound the classifier's search for `>]`. A table of the position of the next `>]` after each token would make each skip constant-time and leave every answer as it is. That should fix the unclosed-list cases in section 1, with or without bad characters. It would not fix the runs of bad characters or of closed lists before a `member`. I haven't built it.

If good recovery after a bad character is wanted, that also needs a different design: the classifier and the cursor should agree on where bad characters are, rather than being reconciled at each caller. It belongs in its own change.

**A small correction.** The commit message and the report say that the grid has 5,440 files. I count 5,780 cells (2 × 5 × 17 × 34), of which 5,712 are distinct.

## 4. The narrower version, tried

This replaces the branch's change to that arm. It is the only difference in product code from the branch:

```diff
--- a/crates/cst/src/parser/decls_member.rs   (against the base)
@@ parse_member_block_items
             {
-                let span = self
-                    .next_non_trivia_raw_at_pos_with_span()
-                    .map(|(_, s)| s)
-                    .unwrap_or_else(|| self.source.len()..self.source.len());
+                // A lexer error ends this look-ahead as the end of the file does, and
+                // the file must not be drained past it. The member block ends there.
+                let next = self.next_non_trivia_raw_at_pos_with_span().map(|(_, s)| s);
+                if next.is_none()
+                    && let Some(span) = self.next_lexer_error_span()
+                {
+                    self.errors.push(ParseError {
+                        message: "expected a member after these attributes".to_string(),
+                        span,
+                    });
+                    break;
+                }
+                let span = next.unwrap_or(self.source.len()..self.source.len());
```

`cursor.rs`, `decls_binding.rs`, `decls_repr.rs` and the `bump_approved_keyword` calls in `decls_member.rs` stay as on the branch.

**Comparison of trees and errors.** I parsed the grid's 5,780 cells and 1,153,712 damaged snippets, each as an implementation and as a signature file, at the default language version. The damage was the six new backtick fills, and a backslash between spaces. That makes 2,318,984 parses per version and build.

| | base | branch | narrower |
|---|---|---|---|
| panics, release | 503 | 0 | 0 |
| panics, debug assertions | 2,100 | 0 | 0 |
| parses that lose text | 0 | 0 | 0 |
| parses with no error | 22,544 | 22,544 | 22,544 |
| other parses whose tree moved from the base, release | – | 2,681 | 2,681 |
| other parses whose tree or errors moved from the base, release | – | 4,274 | 4,274 |

In a release build, the branch and the narrower version move exactly the same set of trees relative to the base. Where the branch agrees with the base, so does the narrower version. I didn't check why the 22,544 have no error. The number is the same in all three.

**Tests on the narrower version**, optimised and with debug assertions:
- The grid's tests (with the replacement test) and `parser_panic_sweep`: 10 passed. Its two fresh-seed sweeps are ignored by default, and I didn't run them.
- `damage_at_every_gap_of_a_snippet_parses_without_panicking`: passed.
- Clippy on the library: clean. `cargo fmt` re-wrapped one statement after the test run. The diff above is the formatted one.

**Time.** Besides round 5's input in section 1, the inputs of rounds 1 and 3 are linear too:

| input | narrower, 1,000 to 8,000 |
|---|---|
| round 1: a run of `\` before `inherit` | 0.2 to 1.5 ms |
| round 3: a run of `\`, then as many `[<A>]`, before `inherit` | 0.6 to 4.8 ms |

**Not run:** the rest of the `cst` suite, the corpus sweeps, the `sema` and server tests, and a comparison of the lost members with what F# keeps.
