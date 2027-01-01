**Verdict: don't patch this design; restart.** I read code only and built nothing; the recommended design is untested.

**1. One cause?** Yes, for findings 2–8. `friends.rs`, `FriendScope` and `dotted_name` work out reach again from source text, beside the resolver. Finding 2 is the same mistake in inference: the check runs after types have spread. Findings 1 and 9 concern tests.

**2. Recommended rule:** Resolve and infer the project twice, once with the public view of the libraries and once with a granting library's friend-visible declarations made public. Keep an answer only where both runs agree.

- The walk doesn't change, so reach comes from the resolver. Answers can only be removed.
- Projects with no granting library never build the second view.

**Rejected: marked declarations in the walk** (#999, step 1). There are about 50 `is_public` checks in sema, and each missed one is a wrong answer. Every project runs that code.

**Rejected: names without reach.** I estimated it with a script over a local PawPrint.Test checkout. Even leaving out most members, it hits about 124,000 of 288,000 dotted name parts. Counting only libraries whose DLL names the test project, it's still about 65,000. These are overestimates (F# `private` counts as internal), but far too high.

**3. What goes** (about 950 lines): the name and route half of `friends.rs` (~520), and the sema checks (~440).

**What stays:** reading `InternalsVisibleTo` (~150), the `friend_assembly.rs` changes, and the grid's programs.

**New** (rough guesses):
- Friend view in the reader, ~300. It must use the F# signature, because IL marks F# `private` as internal too. It must also add internal abbreviations and union cases. If a declaration can't be matched, treat the library as unread.
- Comparing the two runs, ~250. Compare by assembly, path and member, or by file and range, never by handle or item number. `rekey_names` and the comparison in `unread_reference.rs` are starting points.
- Server and gate wiring, ~200. Incremental folds must reuse the raw runs, not the combined result.

**Parts, each right alone:**
1. Reader view, with no consumer.
2. Comparison, used only by tests.
3. Switch on, with measured costs.

**What users lose:** only answers where the runs differ or the second declines. I expect fewer than 758, but that must be measured. The price is up to double the resolving and inference time, plus memory, wherever a library grants anyone. FsCheck, Newtonsoft.Json and NUnit all do.

**Decision for the maintainer:** may we skip a library whose grants certainly name another project? `assembly_name_for_project` is on `main`, but documents itself as the evaluation's name, not proof of the build's. Issue #2502 itself says "names the project (or may name it)". Skipping would avoid most second runs. It also narrows a gap: with two granting libraries, F# may see only one's internals, which neither run models.

**Tests**
- *Completeness of the view:* compile each library twice, with `internal` plus a grant, and with `internal` erased. The first's friend view must equal the second's public view.
- *Answers:* FCS grid and generated programs, pinning each occurrence's answer or decline, including inferred types.
- *Safety:* combined answers are always a subset of today's; projects without grants don't move.

**Could each finding still happen?**

| # | Finding | Still possible? |
|---|---|---|
| 1 | Hostile-input table row | Yes; add the row |
| 2 | Type spreads from a declined member | No, if published types are compared too |
| 3 | `ModuleSuffix` | No |
| 4 | `global.` | No |
| 5 | Abbreviation in `open type` | No, if the view includes internal abbreviations |
| 6 | Module-qualified case | No |
| 7 | `M.(++)` | No, if `M` itself gets different answers; pin it |
| 8 | Own binders and parameters lost | No; both runs agree |
| 9 | Weak grid assertions | Yes; pin each occurrence |

"No" for 3–7 assumes the resolver handles the public equivalent correctly. The erased-`internal` grid would check that.

The temporary ref is removed.
