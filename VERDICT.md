**Verdict:** the main question is sound. Narrow the change: drop the abbreviation handling and restart. I only read code and reports; nothing was built or run.

**1. What the findings share**

Rounds 3 to 6 have 11 findings, and none breaks the main question ("does a library have this module and the next name?"). They hit its additions:
- abbreviations: 4
- the set of a library's names: 3
- unread references: 1
- tests: 2
- a doc link: 1

**2. Recommended rule**

Decline a project value if a library that we read has a module or namespace called by a segment **as written**, and has the next name. Don't look at what an abbreviation stands for.

- **Cost:** round 2's version, which looked only at written names, already fixed all 8. Abbreviations account for none of the 45 losses, so dropping them should change neither number.
- **Always declining abbreviated heads is worse.** An earlier, milder rule lost 51 right answers in Unquote and fixed no more real ones.
- **New wrong answers compared with `main`:** none that I can see. The code only replaces an answer with a decline, then returns as before.

**3. What goes** (source, roughly)

- **Abbreviations, 45 lines:** `an_abbreviation_may_reach_a_library`, `abbreviated_modules`, `an_fsharp_library_has`.
- **`WrittenNames` and its `long` list, 30 lines net.** `long` is also scanned on every query, so it's another possible quadratic. Instead, keep one set of keys: cut at the backtick, then remove *every* trailing `Module`. Do the same to the name asked for. This can only add declines.
- **`an_abbreviation_reaches_a_name_of_the_projects_alone`, 50 test lines.**

**What stays:** `record_project_value`, `a_read_library_may_have`, the namespace part and the grids. The `AliasAbove` and `AliasBelow` cells should still decline, because there the library has the written name.

**What users lose:** the same 45. They also keep `main`'s wrong answers through abbreviations. By my reading that's 11 of the 16 scenarios. #2195 covers only an `open` below the abbreviation, so file an issue for the rest.

**For the maintainer: the cost is 135, not 45.** Another 90 go in BinGraph, because one reference can't be read. Any project with an unbuilt reference loses dotted values this way. For types, #2460 left that case alone because of its cost. I'd do the same here (about 30 more lines go), and pin the `unsupported` rows that return to `unread_reference_table`.

**4. Tests for completeness**

- Keep all 16 scenarios. Pin the abbreviation ones as `wrong=#issue`, and fail on any other wrong answer.
- Property test for names: every spelling that a simple reference version generates is found, and memory stays within a fixed multiple of the input.
- Add N abbreviations with N uses, and N long `Module` names with N uses, to `walk_cost_scaling.rs`.
- Compare with `main` over the grids and corpus: each answer is `main`'s or a decline.

**5. Could each finding still happen?**

| Finding | After narrowing |
|---|---|
| R3.1 `global.` abbreviation | yes, as on `main`; pinned |
| R3.2 two abbreviations of one name | yes, as on `main`; pinned |
| R3.3 ``WidgetModule`1`` | no |
| R3.4 rescanning per use | no |
| R4.1 quadratic memory | no |
| R4.2 unread reason | no; `main`'s behaviour if the unread part goes |
| R4.3 binder check | already fixed; keep |
| R5 doc link | already fixed |
| R6.1 abbreviation below its use in `rec` | yes, as on `main`; add a pinned row |
| R6.2 quadratic abbreviation search | no |
| R6.3 FCS leaf ignored on rejected lines | **yes: fix it in any case.** Five cells say `fcs=- ours=L` |

Round 6 has real defects, so `CLAUDE.md` says to park this branch and restart from `main` at round 1.

I removed the `refs/tmp-2476` refs. I also fetched `origin/claude/cloud-report/2476`.
