**Verdict: land go-to-definition alone.** Hover should only stop saying "No definition available" in projects where the symbol sets are tried. Delete the hover decision, the shared environment and most of the message wording. The branch's tree is identical to the one round 5 reviewed, so all five of its findings are still open.

## What the findings share
There isn't one bug, but the findings cluster in the parts added around definition:
- **Hover (4.1, 4.2, 5.1; also 1.1, 2.3, 3.1).** Hover's `None` means "not tried", "sets disagree" or "found but undescribed", and the fallback treats them alike.
- **`RequestEnv` (5.2, 5.4).** It is an optional slot read and filled inside a function with early returns.
- **Message (4.3, 5.5).** It promises more than the refusal knows.
- **Test (4.5, 5.3)** and **double scan (4.4)** are loose ends. 4.4 is fixed.

One loop for both isn't simpler: definition needs "all equal, else nothing", while hover needs a three-way decision and an invented message.

## What goes and stays
I built a sketch. Added product lines fall from about 720 to 290 (excluding unit-test files).

**Goes**
- `handlers/symbol_sets.rs` (267 lines) and hover over the sets.
- "Depends on the build's `#if` symbols".
- `RequestEnv` and the `_over_sets`/`_with` functions.
- `version_doubted` and the three verdict phrases, with their tests.

**Stays**
- The search, the limit and reuse between sets.
- A 45-line definition loop that stops at the first set that declines, differs or skips the cursor's code.
- The FCS, real-symbols, counts and states tests.

**New**
- If a set's references failed transiently, answer nothing over the sets; the next request retries. That replaces environment sharing.
- If hover can't describe a name and the refusal says the sets are tried, it stays silent. It reads the same record definition does, without folding.
- One sentence in the warning: hover and find-references don't see other files; definition does only where every way agrees.

When hover returns, show the agreed hover or nothing, and give "found but undescribed" its own case.

## What users lose meanwhile
- Cross-file hover in these projects, which they lack today too.
- "No definition available" explanations there, including the true ones.
- The names and limit in the message for the 3 of 71 projects past it.
- With on-demand restore on, cross-file definition while a restore is failing.

It stays consistent: hover is sometimes silent where definition answers, but never contradicts it.

## The test that shows it's complete
At every position of generated projects:
- a given definition equals the real-symbols server's;
- hover never says "No definition available" where definition answers.

Add two fixed cases:
- **Round 5's repeated module.**
- **A path split by an `#if`** (`A.` / `#if NET8_0` / `a` / `#else` / `a` / `#endif`). With the skipped-code check removed, definition answered inside the skipped branch, yet all existing `symbol_sets_answers` tests still passed. The current tuple test checks only hover.

## Could each finding still happen?
| finding | under the narrower claim |
|---|---|
| 4.1 absent or differing hovers | No, message deleted |
| 4.2 inactive position | No, but definition needs the check too |
| 4.3 later refusals unreported | Partly: the message no longer promises an answer, but doesn't name the second reason |
| 4.4 double scan | No |
| 4.5 cancellation too early | No |
| 5.1 hover contradicts definition | No (*ran*) |
| 5.2 repeated SDK discovery | **Yes**, cost only: once per set per cold fold, in projects that recorded no SDK root. Fix separately if it measures badly |
| 5.3 late cancellation accepted | No: the sketch asserts `seen == at` for an interrupted request and `seen < at` for a finished one, and passes |
| 5.4 environment evicted mid-request | It can be rebuilt, but nothing relies on sharing it: definition compares locations |
| 5.5 completion wording | No, completion isn't mentioned |

## Ran and only read
- **Ran:** the sketch's five `symbol_sets` integration tests, including my probes (all pass; 49 definition or hover answers in refused projects matched the real symbols), and the answers group again without the skipped-code check.
- **Not run:** the FCS test, unit tests, Clippy, any other suite, or the transient-restore rule.
- **Only read:** the SDK discovery and eviction paths.

## Loose ends
- The sketch leaves one warning: the `expect(dead_code)` in `semantic/symbol_sets.rs` must go.
- In the split path, a cursor on the `#if NET8_0` line itself goes to `a`. A server told the real symbols does the same, so this isn't specific to symbol sets.

The sketch is `definition-alone.patch` beside this file. It applies to 55c6faffc.
