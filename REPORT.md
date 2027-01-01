# #2208: the whole-list check, after Codex round 4

**Commit:** `ab96718dc` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main` (`814728031`). It answers Codex round 4, which reviewed the change as `5fb1255de` (my `4d9c1d66b`). Earlier reports are in this branch's history.

## The two findings

**1. A declaration without a number could vanish.**
- **The fix on the Rust side:** before probing, `check` goes through F#'s records and fails the run ("F# gives a declaration of a compared kind no number") on any declaration of a compared kind that has no number. A declaration is a record from its definition that declares itself, and "compared" is decided by `kind_of`.
- **The fix on the F# side:** `isNumberedDeclaration` no longer catches exceptions, so where FCS throws, `fcs-dump` fails.
- **Mutation:** with union cases not numbered, `every_symbol_has_one_pinned_outcome` fails on the new divergence ("`Case1` … no number").

**2. An extension member in a module was numbered.**
- **The fix:** a value is numbered when it isn't a member and is `IsModuleValueOrMember`. That is exactly when `uses-project` gives it the kind `module`, which `kind_of` compares.
- **The test:** the fixed numbering projects now hold `type System.Int32 with member x.Twice`, used as `(3).Twice`. The test requires its records to have no number, and requires that it saw some.
- **Mutation:** with the old rule, the test fails with "`Twice` … must have no number, not [15]".

## Other ways the check could count less

I went through the check for every way a declaration could fail to get a line or a count. After this change, each one fails the run or has a line:

| Way | What happens |
|---|---|
| A project FCS reports an error in | skipped, with a `skipped fcs-errors` manifest line for the project |
| A file the server doesn't answer as this project's | `not compared: not served` |
| A declaration of a compared kind with no number | fails the run (new) |
| A kind `kind_of` doesn't know | fails the run |
| FCS throws while classifying a declaration | `fcs-dump` fails (new) |
| A compared declaration only in a signature | fails the run |
| A declaration's file that FCS didn't report on | `expect` panics |
| No probe position | `not compared: no probe` |
| A records kind FCS gives no value kind (`symbol_kind` null) | not compared; not a declaration of a compared kind |

The last row is the only one that counts less without a word. It covers a symbol whose kind FCS can't give. `fcs-dump`'s `symbolKind` returns null when an accessor throws. I haven't seen it happen on the corpus, as no declaration of a compared kind was left without a number.

## A pinned outcome moved, for the better

The rebase onto today's main brought in #2556, "Read any application as the source of an anonymous record's copy-and-update". In `every_symbol_has_one_pinned_outcome`'s Kinds fixture, `anon`'s list missed the use in `{| anon () with Beta = "c" |}` (line 82). It now has it, so the two lines saying it differed are gone from `whole_list_outcomes.txt`. The corpus manifest doesn't move.

## PR text

**Check find-references' whole lists against F#'s own symbol equality (#2208)**

**History.** This restarts `claude/parked-references-by-links-2208`, which reached Codex round 5 with a real defect. It narrows that change as an independent design review proposed: one symbol is whatever F#'s own equality says, and only module-level values and functions, types and union cases are compared. The restart has had four Codex rounds so far, and this is its fifth commit under review.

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

| Check | On | Result |
|---|---|---|
| `cargo fmt --check` | `7edc043a3` (the same tree but the pinned manifest) | pass |
| Workspace clippy, `-D warnings`, all targets, all features | `7edc043a3` | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | `7edc043a3` | pass |
| Lint job | `7edc043a3` | pass |
| `borzoi-corpus-diff` tests, ignored included | `7edc043a3` | 111 + 80 pass; `every_symbol_has_one_pinned_outcome` failed on the moved `anon` lines; regenerated, and it passes on `ab96718dc` |
| The numbering tests and the pinned outcomes, after the change | `ab96718dc` | pass |
| Corpus gate, regenerated | `7edc043a3` | 0 divergences; the manifest is unchanged |

I didn't run codex.
