**Verdict: one cause behind most findings. Restructure, don't narrow which projects are served.** I read code only; nothing was built or run.

**Cause.** Each set re-enters `resolved_prefix_in`, which finds the SDK root, confirms or builds the environment, folds, and may evict. `SdkRoot` memoises one step of that. The parked branch's `RequestEnv` had the same flaw (its round 5: discovery still repeated, slot unfilled on cache hits).

**Recommendation.** The first set uses the ordinary entry. Every other set folds over the environment that fold returned, through a function that cannot look up a root or environment.
- Extract `resolved_prefix_in`'s second half as `fold_over(key, parses, env, base)`. It reuses a cached fold only for the same parses and environment. `base` is the set's own previous fold, else the first set's.
- Definition infers over the resolution it already holds, never re-entering.
- The loop's local variable keeps the environment alive, so eviction code stays unchanged.
- If the first fold is retryable, stop. That is the only such check.

Land the extraction first, as a no-op PR.

**Rejected.** Refusing when the environment is uncached or evicted makes answers depend on cache history. Fewer sets loses users and still repeats work.

**Goes** (estimates)
- About 130 product lines: `SdkRoot` and its parameters, `LocatedFile.sdk_root`, the `test-support` gating, the `transient` result and its test switch, `unread`, and both searches for another set's fold.
- About 240 test lines: `only_folds_and_parses_grow…`, `a_referenced_member_is_looked_up_once`, `a_request_after_a_stopped_one…`, `one_line_index…`, `an_inference_that_failed_transiently…`.

**Stays.** `Found` and locating once after agreement, `reads`, the directive-line rule, hover and message changes, the answer, state and FCS tests, and `a_second_symbol_set_costs…`. New code is about 60 lines, plus about 130 moved.

**Users lose** nothing I can identify. After an eviction, the next request folds cold, as today.

**The one test.** A unit test with `NameTableCap(0)`, so every fold evicts. On generated projects that include referenced members and entities, every position must answer as under the default cap. Each request over sets builds one environment and asks the host no more often than the same project without `#if`. Require some referenced-target answers. From reading, today's branch should fail it; confirm that first.

**Cost claim.** Only this: "However many sets there are, a request obtains its environment once, as an ordinary request does; it folds at most 32 times." Drop "everything else is identical" from the plan and the test docs. The author measured 32 root searches at 18.9 ms in total, so the real concern is unverified hostfxr versions, which fork for each ask, and the 10 s budget for each ask.

**Could each finding still happen?**

| Finding | Still possible? |
|---|---|
| R7 SDK discovery per set | No: only the first set can search |
| R7 line index per set | No: located after agreement (already fixed) |
| R8 source lookup per set | No: same |
| R8 discovery in revalidation | Not per set. One ordinary entry can still ask twice, as on main |
| R9 stale root | No: the root is never stored |
| R9 eviction changes answers | No: one held environment |
| R9 canonicalisation per set | No: the first entry only |
| R9 vacuous lookup test | Test and claim deleted |

Round 2's repeated restores and round 5's inference retry also become impossible.

**Process.** The report calls this branch a restart, and it has had real defects since round 5. `CLAUDE.md` says to stop and ask the user then, and also when a review proposes a different design. This needs the user's decision before work starts.

I read round 9's head, `47e93f80c`; origin's branch (`334bf16ad`) appears to be the same change on an older base. My temporary refs are removed.
