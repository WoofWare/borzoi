# #2208: the whole-list check, after Codex round 3

**Commit:** `4d9c1d66b` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main` (`870379e66`). It answers Codex round 3, which reviewed the change as `796a0ec93` (my `a0069b192`). Earlier reports are in this branch's history.

## What changed

- **The P0:** `moved_type_parameter.rs` (new on main with #2531) builds a `ProjectUse`. It now has `symbols: Vec::new()`, as type parameters aren't numbered. After the rebase, `cargo check --workspace --tests --all-features` is clean.
- **The shortcut stays.** You asked me to time dropping it, and it costs far more than a second.

## Timing the shortcut against full pairwise numbering

I built two versions of `fcs-dump` from this commit:
- **before:** today's numbering, with the shortcut by name, and the slow path for constructors and abbreviations;
- **after:** every use compared with every numbered declaration, with `lookupNames`, `mayEqualAnotherName` and `symbol-numbers-check` deleted.

**The input.** The largest input I could give it in one request is WoofWare.PawPrint with WoofWare.PawPrint.Domain, whose project it references, in Compile order. That is 147 files (one generated file is missing from the checkout) and 128,813 uses, of which 37,217 are numbered. F# reports 261 errors, because the NuGet packages weren't referenced. I ran the whole `uses-project` request, alternating the builds. Another check was running on the machine throughout, the same for both.

| Numbering | Round 1 | Round 2 | Round 3 |
|---|---|---|---|
| before (the shortcut) | 33.2 s | 34.4 s | 30.7 s |
| after (full pairwise) | 71.2 s | 70.1 s | 67.9 s |

**Result: about 36 s slower, so the shortcut stays as it is, and round 4 reviews that.**

- **Both versions gave the same `SymbolNumbers`** to every one of the 128,813 uses.
- **My earlier estimate was wrong:**
  - **What I claimed:** in the last report, from WoofWare.PawPrint.Domain alone (34 files), I said pairwise numbering couldn't be told from the noise.
  - **Why it was wrong:** on a project four times the size it doubles the request, because the cost grows with uses times declarations.
  - **What it means for a sweep:** one that drops the shortcut would cost about that much more per large project.

## PR text

**Check find-references' whole lists against F#'s own symbol equality (#2208)**

**History.** This restarts `claude/parked-references-by-links-2208`, which reached Codex round 5 with a real defect. It narrows that change as an independent design review proposed: one symbol is whatever F#'s own equality says, and only module-level values and functions, types and union cases are compared. The restart has had three Codex rounds so far, and this is its fourth commit under review.

**What the check does.**
- **The claim:** for each compared symbol declared in a project's implementation file, the corpus gate asks find-references at the declaration, without the declaration, and compares the list with every record F# counts as the same symbol (`FSharpSymbol.IsEffectivelySameAs`, the relation `GetUsesOfSymbol` filters by).
- **The manifest:** each symbol gets a line: `same`, `differs` (with the places missing, extra, not a use, or given twice), `declined`, or `not compared: <why>`.
- **What it changes:** it's a test gate only. It doesn't change what the server answers.

**How records are grouped.**
- **The numbers:** `fcs-dump uses-project` numbers the declarations of the compared kinds and their constructors, once per request, and gives each record the numbers of those it equals.
- **Who gets none:** locals, parameters and members.
- **The shortcut:** a record is compared with the declarations its names could mean. A constructor or an abbreviation is compared with every numbered type and constructor, because a call through an abbreviation equals the abbreviation, whose name it doesn't have.
- **How it's tested:** against a comparison of every pair, on fixed projects and on 300 generated namespaces of classes, generic classes and chains of abbreviations with repeated names. On the largest corpus project it gives the same numbers as a comparison of every pair, in half the time.
- **Several numbers:** F#'s equality isn't transitive, so a record can carry several numbers, and then every symbol involved is refused.

**On the corpus:** 0 divergences. Of 1,602 declarations compared or refused, 1,309 lists are the same as F#'s, 272 differ, and 21 aren't compared.

**Why the 272 differ.** Each missing place is classified by what the manifest records there.

| Why the place is missing | Lists missing only for this reason | Places, over all lists |
|---|---|---|
| The resolver declines qualified access | 56 | 1,384 |
| The resolver records nothing there | 39 | 222 |
| The resolver: unbound name | 7 | 103 |
| The resolver: shadowable type | 3 | 103 |
| The oracle's range is ambiguous | 5 | 9 |
| A use in a signature file | 20 | 398 |
| A value declared in a file with a signature, used from a later file (see below) | 100 | 179 |
| More than one of these | 42 | |

Two listed places are not uses; both are in lists that also miss places for other reasons.

**The 100 lists of values declared in a file with a signature.**
- **Which code:** all 100 are in WoofWare.Incremental, such as `Scope.height`, `Cutoff.never` and `Bind.invariant`. Each value is declared in a `.fs` that has a `.fsi`.
- **What goes wrong:** its uses in later files resolve through the signature, and a search from the implementation's declaration doesn't reach them.
- **The smallest project:** `Q.fsi` (`val height : int -> int`), `Q.fs` and `U.fs` (`let h = Q.height 3`).
  - With the signature, find-references at `Q.fs`'s `height` answers an empty list.
  - Without the signature, it lists the use.
- **Why this matters most:** it's the one reason here where the server gives a wrong answer about ordinary code the resolver understands.
- **The fix (2208a):** a refusal for a target that a later file may name through a signature file. That would make these 100 lists, and the 20 that miss only signature-file uses, refusals instead of wrong lists.

**The other reasons** are places where the resolver gives no answer. #175 will make the server say so.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwLtepS6KME4RYrKxuT

## Checks

| Check | On | Result |
|---|---|---|
| `cargo check --workspace --tests --all-features` | `4d9c1d66b` | clean |
| Workspace clippy, `-D warnings`, all targets, all features | `4d9c1d66b` | pass |
| `borzoi-corpus-diff` tests, ignored included | `4d9c1d66b` | 111 + 81 + 6 pass, both numbering tests among them |
| Corpus gate, exact manifest | `4d9c1d66b` | 0 divergences; the manifest doesn't move |
| `cargo fmt --check`, `cargo doc -p borzoi-corpus-diff`, lint | `effad1d05`, the same change one rebase earlier | pass |
| Corpus gate, regenerated | `effad1d05` | 0 divergences; the manifest is unchanged |

The last rebase brought in #2544 (sema tests) and #2546 (cst). I reran clippy, the `corpus-diff` tests and the exact gate after it.

I didn't run codex.
