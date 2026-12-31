**Verdict:** keep the feature, but replace the search and its counted budget with a limit decided from the text before any file is parsed. My sketch of that gives the same generated-test totals as step 4 (108 answers, 388 declines).

## The rule
> A project is tried if its `#if`/`#elif` lines mention at most 5 undecided names, and sets × files is at most 1,024 or four times its files, whichever is more.

- **Names** come from a scan of every line spelt as a condition, including those in skipped regions, strings and comments. The preprocessor reads conditions only at line starts, so the scan covers every name a parse can read. *Ran:* 20,000 random texts × 32 assignments × 2 language versions, no miss.
- **A scan bug can't cause a wrong answer.** A set's fold still refuses a file that reads an undecided name.
- **Cost** (*ran*, debug build, loaded machine): the dearest shapes I tried, at 1,024 readings, took 5–6 s for definition plus hover. A 306 KB scan took 4 ms. Memory is about 125 MB (*inferred* from your 780 MB for 6,400 readings).

## The alternatives
- **Counted budget:** its outcome depends on reuse, so on caches and hash order. Any work it doesn't count is the next finding.
- **Budget with a cached outcome:** it stores whichever outcome the caches happened to give.
- **Sets across requests:** the same text answers differently over time, by design.

## What users lose (*inferred*)
- **Name limit:** nobody. The report's count used nearly the same scan and found at most 5 names.
- **File limit:** the 56 projects with at most 4 sets are never refused. The other 15 are refused only above 128 files (8 sets, 8 projects), 64 (16 sets, 5) or 32 (32 sets, 2).
- The 71 projects average 31 files. I had no per-project sizes, so the loss is between 0 and 15. The count script's output has `files` and `worlds`: check it before fixing 1,024.
- **New loss:** a large project where one file reads many names, such as 200 files and 32 sets, which step 4 answers in 4.6 s.

## The findings of rounds 2 and 3

| finding | under the rule |
|---|---|
| Step 3: leftovers of refused or interrupted searches; linked files | Gone. Old folds are dropped before work starts; per-file caches keep only their size bound |
| Step 3: stale names; check between files | Gone: no seed, no running count |
| Step 3: language-version reparses | A fixed number per reading, so inside the bound |
| Step 4: resolution and inference work; refused variants | Bounded; gone |
| Step 4: exhausted hover; hash order; stale `TooMany`; second search | Gone. Hash order then affects only cost; the sketch picks the lowest set anyway |
| Step 4: repeated restore | Still needs one env per request |
| Step 4: hover against definition; the test exemption | Already fixed; keep |
| Step 4: lint and rustdoc | Still to fix. The sketch boxes the verdict; two 8-argument functions still fail Clippy (pass a `FoldKey`) |

## What code goes
- The closure search, `Effort`, the seeded start, the fold clock and least-recently-used list, and the code that records and carries over the verdict.
- The planned 64-set cache isn't needed: a project holds one group of sets. Keep the per-file bound.
- The sketch removes about 310 net lines of product code.

## Tests
1. A table of names × files at the boundary.
2. The scan property above.
3. A state that was edited, interrupted or asked twice must equal a fresh one, for definition, hover and message.
4. Keep the told-the-real-symbols and FCS comparisons, and one pinned cost test. Delete the budget tests.

## Contradictions in step 4 today
- **First request against second, and hover against definition** (*ran*, 12 fresh states, six files). Every first hover said "No definition available". Every second said "Depends on the build's symbols… Go to definition still finds it", while definition returned nothing. The sketch gave one outcome in all 24.
- **Warning against answers** (*ran*). Before any request, the warning doesn't mention the sets. After an edit that adds five names, it still says both ways are answered, until the next request gets nothing. The sketch computes the verdict with the refusal, and was right both times.
- **Failed restore** (*read*). The `Effort.transient` comment says a one-fold request also answers nothing past such an env. It does answer: `resolved_prefix_in` folds without caching. The sketch shares the failed env uncached, which is untested.
- **Single-file fallback where sets disagree** (*ran*, six shapes): no wrong answer.

## Still more complicated than needed (*read*)
- Hover runs definition over all sets, then locates and loops over them again. One loop could return both.
- `identifier_range` lexes by hand and gets double-backtick names wrong. Omit the range instead.
- `over_symbol_sets`'s doc comment appears twice.

## Files
In this branch:
- `static-limit.patch` applies to e9b1e9b41. Its `symbol_sets` tests pass; I ran no wider suite. It deletes the message-wording test, which needs rewriting.
- `dr_probe.rs` holds my probes, written for the sketch; it needs a `mod` line.

My worktree, build folder and refs are removed.
