# #2208: the whole-list check, after Codex round 5

**Commit:** `4baa52ae4` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main`. It answers Codex round 5, which reviewed the change as `fff5021fe` (my `ab96718dc`). Earlier reports are in this branch's history.

## The two findings

**1. `symbol-numbers-check` is in the usage text and in `RESOLVING`.**
- **Where:** the usage text is `fcs-dump`'s, and `RESOLVING` is the table in `crates/sema/tests/all/fcs_dump_unresolved_sdk.rs`, which requires every listed command to refuse when the SDK can't be found.
- **Its row:** the same as `uses-project`'s: paths on stdin, exits nonzero.
- **The test:** `fcs_dump_unresolved_sdk` passes (4 tests, ignored included).

**2. Numbering is asked for.**
- **The request field:** `uses-project-batch` takes `"symbolNumbers": true`, a new field that defaults to false. Only then is each record `projectSymbolUse`'s record extended with `SymbolNumbers` (`numberedSymbolUse`). Without it, no numbering code runs and no field is written.
- **Who asks:** `corpus-diff`'s project oracle sets it, as the whole-list check reads it.
- **Who doesn't:** every other path is unnumbered, as on main. That is the one-shot `uses-project`, the graph requests, the per-file requests and `check-currencies`.
- **On the Rust side:** a record without numbers parses as unnumbered. A declaration of a compared kind without one fails the run, so a request that forgot to ask can't shrink the check quietly.

**Byte for byte.** I ran WoofWare.PawPrint.Domain (34 files) through `fcs-dump` built from this commit and from main. Main's build is the qualified-values branch, whose `fcs-dump` doesn't differ from main. Both gave the same bytes:
- the one-shot `uses-project`: 26,317,046 bytes, identical;
- a `uses-project-batch` request without `symbolNumbers`: 15,668,059 bytes, identical.

## PR text

**Check find-references' whole lists against F#'s own symbol equality (#2208)**

**History.** This restarts `claude/parked-references-by-links-2208`, which reached Codex round 5 with a real defect. It narrows that change as an independent design review proposed: one symbol is whatever F#'s own equality says, and only module-level values and functions, types and union cases are compared. The restart has had five Codex rounds so far, and this is its sixth commit under review.

**What the check does.**
- **The claim:** for each compared symbol declared in a project's implementation file, the corpus gate asks find-references at the declaration, without the declaration, and compares the list with every record F# counts as the same symbol (`FSharpSymbol.IsEffectivelySameAs`, the relation `GetUsesOfSymbol` filters by).
- **The manifest:** each symbol gets a line: `same`, `differs` (with the places missing, extra, not a use, or given twice), `declined`, or `not compared: <why>`.
- **What it changes:** it's a test gate only. It doesn't change what the server answers.

**Only the check asks for numbers.** `uses-project-batch` numbers symbols only for a request that sets `symbolNumbers`, which `corpus-diff`'s oracle does. Every other request, and the one-shot `uses-project`, answers byte for byte as on main.

**How records are grouped.**
- **The numbers:** `fcs-dump uses-project` numbers the declarations of the compared kinds and their constructors, once per request, and gives each record the numbers of those it equals.
- **Who gets none:** locals, parameters and members.
- **The shortcut:** a record is compared with the declarations its names could mean. A constructor or an abbreviation is compared with every numbered type and constructor, because a call through an abbreviation equals the abbreviation, whose name it doesn't have.
- **How it's tested:** against a comparison of every pair, on fixed projects and on 300 generated namespaces of classes, generic classes and chains of abbreviations with repeated names. On the largest corpus project it gives the same numbers as a comparison of every pair, in half the time.
- **Several numbers:** F#'s equality isn't transitive, so a record can carry several numbers, and then every symbol involved is refused.

**What it counts.** Before probing, the check counts the declarations of the compared kinds in F#'s records, and fails on one that `fcs-dump` left without a number. Every other way a declaration could drop out fails the run or has a manifest line.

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

All of these ran on `4baa52ae4`.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 111 + 81 + 6 pass |
| `borzoi-sema`'s `fcs_dump_unresolved_sdk`, ignored included | 4 pass |
| Corpus gate, regenerated | 0 divergences; the manifest is unchanged |

I didn't run codex.
