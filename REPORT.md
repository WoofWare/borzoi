# #2483 (restart): after Codex round 2

**Commit:** `25ce2eee5` on `claude/type-lists-need-every-spelling-2483`, one commit on `origin/main` (`870379e66`). It answers Codex round 2 of the restart, which reviewed `f14dffa6d` (my `20edce309`). Earlier reports are in this branch's history.

## What changed

**The second list of keys is gone, and with it every question about who uses an abbreviation.**
- **The rule now:** an identifier with the type's key on the right side of any type abbreviation (`TYPE_ABBREV`) in the searched files refuses the list. That is the type's own file and every later implementation file, anywhere in them.
- **Nothing else is asked:** not whether the abbreviation is used, where it stands, or what else it's called.
- **The refusal has a reason of its own,** `UsesUnknown::AnotherName { name, document, line }`. Its message: "Find-references can't list every use of this type. `Alias` in `<document>:<line>` is another name for this type, and its uses aren't followed."
- **The old message is restored:** `UnresolvedSpelling` no longer mentions abbreviations.
- **Measures and inline IL:** a measure abbreviation (`type Length = int<T>`) is a `TYPE_ABBREV` too, and so is an inline IL type's abbreviation. Both count.
- **Other ways to give a type another name:** I didn't find a fourth one. A module abbreviation names a module, and `open type` and type extensions don't give the type another name.
- **What this fixes:** the three findings about following an abbreviation's uses are gone with the code. Those were its other spellings, a use before the abbreviation in a recursive group, and the time for a file with many abbreviations.

**The fourth finding, blanks and comments before the `<`.** When F#'s records of `T` and `T<int>` are joined into one place, anything blank or in a comment (`// …` to the line's end, `(* … *)`) before the `<` is skipped. This applies in both places: the gate's `missing_type_use` and the spelling test.

**Tests.**
- `a_type_an_abbreviation_names_gives_no_list` checks two cases, requiring the new reason with the abbreviation's name and line:
  - an unused `type Alias = T`;
  - a measure abbreviation, `type Length = int<T>`.
- In `references_type_spellings`, the two rows with an abbreviation that is never written again are now expected to refuse.
- The refusal census and the served-target census name the new reason.

## What it costs on the gate's projects

A text search finds three project types named on an abbreviation's right side:

| Type | Abbreviation | Sampled lists that go |
|---|---|---|
| WoofWare.Incremental's `[<Measure>] type stab` | `type StabilizationNum = int<stab>` | 1 place (in `StabilizationNum.fsi`, already expected to be declined; its three lines drop out) |
| WoofWare.Expect's `[<Measure>] type pos` | `type Position = int<pos>` | none: no sampled place moves |
| WoofWare.PawPrint's `IntrinsicMethodKey` | `type IntrinsicMethodKey = IntrinsicMethodKeys.IntrinsicMethodKey` | none: no sampled place moves |

Regenerated, the manifest is the same as in round 2. Against `origin/main` that is still 335 places, plus `Observer` and `stab` in signature files, which were expected to be declined and now are. The gate samples places rather than asking at every declaration. So for `pos` and `IntrinsicMethodKey` I can't say from the manifest whether their lists were given before; they may not have been sampled, or may already have been refused.

## Checks

All of these ran on `25ce2eee5`.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc` (`borzoi`, `borzoi-corpus-diff`), `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 106 + 78 + 6 pass |
| `borzoi` tests | 1,275 unit + 840 integration + 6 + 3 doctests pass |
| The references groups, ignored included | 55 pass |
| Sweeps for `lsp` | 11 pass |
| Corpus gate, regenerated | 0 divergences; the manifest doesn't move |

Since then, main has gained #2552 and #2556 (cst). I haven't rebased onto them. I didn't run codex.
