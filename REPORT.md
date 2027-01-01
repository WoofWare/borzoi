# #2483 (restart): after Codex round 1

**Commit:** `20edce309` on `claude/type-lists-need-every-spelling-2483`, one commit on `origin/main` (`870379e66`). It answers Codex round 1 of the restart, which reviewed `b5cd35010` (my `7d9b8a391`). The previous report is in this branch's history.

## The three findings

**1. P1: a call through an abbreviation (`type Alias = T`, then `Alias 1`).**

**The rule.** The scan keeps a second list of keys, the abbreviations' names.
- **Adding to it:** when an identifier with the type's key stands inside a `TYPE_ABBREV`, the abbreviation's own name is added to the list. The list carries on to later files.
- **Refusing:** any later identifier with one of those keys refuses the list, whatever the resolver recorded there.
- **What comes free:**
  - the abbreviation's name is declared before its right side, so the declaration itself never counts;
  - an abbreviation whose name isn't written again costs nothing;
  - an abbreviation of an abbreviation is caught, as a use of the first;
  - if no name is found for an abbreviation, the list is refused.
- **The message:** it now says that the place may hold the name of an abbreviation.

**Its cost on the gate's projects.** A text search finds five one-line abbreviations, and three of them name a project type. Regenerated, one place moves: WoofWare.Incremental's `[<Measure>] type stab`.
- **Why it moves:** it is abbreviated by `type StabilizationNum = int<stab>`, and `StabilizationNum` is used later, so its list is now refused.
- **Its answer on main:** that place is in `StabilizationNum.fsi`, where main gave a list although the manifest expected a refusal. Now it's refused, as expected, so its three lines drop out.
- **The total:** the 335 places counted last round are unchanged. There are now two places in signature files whose expected refusal is now given: `Observer`, as last round, and now `stab`. The other two abbreviations' types cost nothing.
- **The simple rule was enough:** the cost is one type, so I didn't add the abbreviation's name as a further key.

**You asked me to check two unresolved right sides,** `type Alias = T<int>` and one written with a path. In both, the right side writes the type's key, so the abbreviation's name is added to the keys whether or not the resolver resolved it. Rows in `references_type_spellings` pin both:
- an abbreviation of a generic instance, called (refused) and never written again (listed, and equal to FCS's list);
- an abbreviation written with a path, `type P = Inner.T`, then `P 1` (refused).

Three more rows cover the rest: an abbreviation that is never written again (listed), one that is called, and one of an abbreviation that is called (both refused).

**Mutation:** with the abbreviation's name never added, the three "called" rows give lists, and the test fails.

**2. P2: the gate's `new T<int>(3)`.**
- **The change:** `missing_type_use` now takes a record of `T<…>` that starts where a record of `T` starts to be that record's place. It is the same symbol's application.
- **What it leaves alone:** a constructor call on its own (`T 3`) stays a use that must be listed.
- **Its effect:** no divergence and no manifest line moved, on either side of the change.

**3. P2: the spelling test's matching.** A listed place now matches a use only when it is exactly the use's range, or exactly its last identifier:
- the place must be non-empty;
- it must start right after a `.` of the use's range;
- it must contain no `.`.

The same `T<int>` join as in the gate applies. The table passes as before.

## Checks

The tree was checked as `788466ad1`, whose message I then amended to give `20edce309`.

| Check | On | Result |
|---|---|---|
| `cargo fmt --check` | `788466ad1` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | `788466ad1` | pass |
| `borzoi` tests | `788466ad1` | 1,275 unit + 839 integration + 6 + 3 doctests pass |
| The references groups, ignored included | `788466ad1` | 54 pass |
| `borzoi-corpus-diff` tests, ignored included | `788466ad1` | 106 + 78 + 6 pass |
| Corpus gate, exact manifest | `788466ad1` | 0 divergences; the manifest doesn't move |
| `cargo doc` (`borzoi`, `borzoi-corpus-diff`), lint, sweeps for `lsp` (11) | `a88a40af3`, the same change before the last rebase | pass |

The regeneration that moved `stab` ran on `a88a40af3`.

I didn't run codex.
