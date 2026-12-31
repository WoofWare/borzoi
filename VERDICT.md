**Verdict: narrow it; don't patch round 3.** I only read code and ran nothing.

**One cause.** The handler re-derives name resolution from spelling and position, so it keeps two hand-written lists:
- "Other ways to write this name": a gap misses a use (round 3, findings 1 and 2).
- "Places that can't be the type": a gap only refuses a list, but each exception invites the next. The `^` exception (round 2) also hid a real use.

**Recommended rule.** List a project type's uses only if every identifier with its name, in its own and later implementation files, has a definite resolver record (definition or resolution) at exactly that identifier. Always refuse a type declared in backticks or starting `op_`.

**Same name.** Use F#'s lookup key (`LookupTypeNameNoArity`): remove backticks, then a final `` `digits ``. Ignore the number, because ``T`0`` finds a plain `T`. Keep the `Attribute` short form. Compiled names don't matter. The `op_` refusal covers operators, including ones F#'s parser inserts; the backtick refusal covers words like `mod`.

**Goes (about 550 lines):**
- `spelling_of`, `in_a_path_to_a_value`, `after_a_value`, `names_a_value` and their helpers (~160).
- The 56-row table and its test (~345).
- Three "keeps its list" tests (parameter, member, module; ~50). Turn them into expected refusals.

**Stays:** the single pass, `UnresolvedPlace`, the message, the refusal tests and the exhaustive-test changes. Add about 15 lines for the key and the refusal.

**What users lose**
- Today 291 sampled places are refused; round 1 refused 319. The path lookup won back those 28, all types with a same-named module.
- Expect at least 319. The other exceptions were never measured separately, so regenerate the manifest before deciding.
- In the author's sample of 40 refused types, 25 stopped at real missed uses.
- If the cost is too high, restore only the module-header exception. It's sound, but won't recover the 28 by itself: the resolver would have to record module qualifiers, as a separate change.
- Backtick and `op_` types: none among about 1,044 type declarations in the cached corpus (text search).
- After #175, each refusal still shows the uses found.

**Test**
1. The corpus gate's "0 divergences" doesn't show completeness: `grade_references` only checks that listed places are real uses. Make it also require every F# use in an implementation file to be in any list given for a project type.
2. Add a small FCS-graded table of spellings: plain, backticked, ``T`1``, ``T`0``, `Attribute` short form, `op_` with its operator, and backticked `mod`. Each must be refused or match F#'s list. Position no longer matters, so it needs no table.

**Could the findings recur?**

| Round | Finding | Now |
|---|---|---|
| 1 | Type parameter refused | Yes, by design |
| 1 | Quadratic search | No |
| 1 | Test consistency, buffer reason | Already fixed |
| 2 | `[^T(1).N]` missed | No |
| 2 | Module value, instance member refused | Yes, by design |
| 2 | Cross-file list fixture | Already fixed; keep it |
| 3 | ``T`1``, `(+++)` missed | No |
| 3 | `u.Child.T` refused | Yes, by design |
| 3 | Quadratic path scan | No, code deleted |

State in the docs and PR that refusing too much is accepted, so reviewers don't report it as a defect.

**Outside the claim; say so**
- Library types: `type_declared_at` returns `None` for them, so their lists are never checked.
- Signature files are skipped (#2208, per the author).
- I didn't check exceptions (`ExceptionCase`), which the check also skips.

The rule doesn't depend on symbol kind, so #175 could extend it to these.

I removed the `refs/tmp-2483` refs.
