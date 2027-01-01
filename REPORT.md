# #2208: the whole-list check, after Codex round 6

**On today's main: no manifest line moves.** I rebased `ab5020ef2` onto `origin/main` at `e8f93181b`, which includes #2566 ("Read a signature that uses an undeclared type in an attribute's argument"), and regenerated the corpus gate. The rebase was clean, giving `7ca924413`. The gate found 0 divergences, and the manifest doesn't change. So I haven't pushed; the branch is still `ab5020ef2`, and the figures below stand.

**Commit:** `ab5020ef2` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main` (`042684387`). It answers Codex round 6, which reviewed the change as `22e1b8bb6` (my `4baa52ae4`). Earlier reports are in this branch's history.

## The three findings

**1. `xmldoc-batch` took `symbolNumbers` and ignored it.**
- **The fix:** `projectRequestOf takesSymbolNumbers` lists the field as known only for `uses-project-batch`. `xmldoc-batch` reads its request with `projectRequest = projectRequestOf false`, so a request that carries the field is refused as holding an unknown field.
- **The test:** `fcs_dump_request_lines::only_uses_project_batch_takes_symbol_numbers` sends one request with `"symbolNumbers": true` to both ops. `uses-project-batch` answers with `SymbolNumbers`, and `xmldoc-batch` refuses.

**2. The changed copy was numbered too.** `uses_paths` takes `symbol_numbers`. The original project asks for numbers, and the changed copy (the perturbation) doesn't. The field is left out of the request unless it's true, so the copy's request is the same as on main.

**3. The URIs were rebuilt for each place.** `file_indices_by_uri` builds the map from URI to file once per project, and `read_answer` looks locations up in it. The unit test builds it the same way.

**A fourth of the same kinds.** I went through the ops and the callers:
- **Fields taken and ignored:** the new field now has one op. Of the one-shot `uses-project`, `symbol-numbers-check` and the graph requests, none takes it.
- **Work other callers pay for:** one candidate was the unit test `a_planted_wrong_type_is_a_divergence`, which asks for numbers. I tried asking without them, but that test runs the whole-list check. The check failed loudly on every declaration ("F# gives a declaration of a compared kind no number"), which is the guard from round 5 doing its job. So the numbers are needed there, and I put the request back.
- **The result:** I found no fourth.

## One manifest line moved, from main

Today's main brought #2559, "Decline a project's value where a library may have the path". It now declines `Map.merge` at WoofWare.Incremental's `DotUserInfo.fs:37`, where FSharp.Core's `Map` might also hold the path. So the list for the project's own `merge` (`Map.fs:6`) misses that use, and the check records it as `differs`, with one `missing` line. That is the check doing its job on a new resolver decline. It's the only move. The declaration count is unchanged, and `merge` was a `same` list before.

## PR text

**Check find-references' whole lists against F#'s own symbol equality (#2208)**

**History.** This restarts `claude/parked-references-by-links-2208`, which reached Codex round 5 with a real defect. It narrows that change as an independent design review proposed: one symbol is whatever F#'s own equality says, and only module-level values and functions, types and union cases are compared. The restart has had six Codex rounds so far, and this is its seventh commit under review.

**What the check does.**
- **The claim:** for each compared symbol declared in a project's implementation file, the corpus gate asks find-references at the declaration, without the declaration, and compares the list with every record F# counts as the same symbol (`FSharpSymbol.IsEffectivelySameAs`, the relation `GetUsesOfSymbol` filters by).
- **The manifest:** each symbol gets a line: `same`, `differs` (with the places missing, extra, not a use, or given twice), `declined`, or `not compared: <why>`.
- **What it changes:** it's a test gate only. It doesn't change what the server answers.

**Only the check asks for numbers.** `uses-project-batch` numbers symbols only for a request that sets `symbolNumbers`, which `corpus-diff`'s oracle does for the original project alone. No other op takes the field. Every other request, and the one-shot `uses-project`, answers byte for byte as on main.

**How records are grouped.**
- **The numbers:** `fcs-dump uses-project` numbers the declarations of the compared kinds and their constructors, once per request, and gives each record the numbers of those it equals.
- **Who gets none:** locals, parameters and members.
- **The shortcut:** a record is compared with the declarations its names could mean. A constructor or an abbreviation is compared with every numbered type and constructor, because a call through an abbreviation equals the abbreviation, whose name it doesn't have.
- **How it's tested:** against a comparison of every pair, on fixed projects and on 300 generated namespaces of classes, generic classes and chains of abbreviations with repeated names. On the largest corpus project it gives the same numbers as a comparison of every pair, in half the time.
- **Several numbers:** F#'s equality isn't transitive, so a record can carry several numbers, and then every symbol involved is refused.

**What it counts.** Before probing, the check counts the declarations of the compared kinds in F#'s records, and fails on one that `fcs-dump` left without a number. Every other way a declaration could drop out fails the run or has a manifest line.

**On the corpus:** 0 divergences. Of 1,602 declarations compared or refused, 1,308 lists are the same as F#'s, 273 differ, and 21 aren't compared.

**Why the 273 differ.** Each missing place is classified by what the manifest records there.

| Why the place is missing | Lists missing only for this reason | Places, over all lists |
|---|---|---|
| The resolver declines qualified access | 57 | 1,385 |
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

All of these ran on `ab5020ef2`, or on its tree before the last amend, which only reverted the test change above.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 111 + 81 + 6 pass |
| `borzoi-sema`'s `fcs_dump_unresolved_sdk` | 4 pass |
| `borzoi`'s `fcs_dump_request_lines`, with the new test | 5 pass |
| Corpus gate, regenerated | 0 divergences; 2 lines added (above) |

I didn't run codex.
