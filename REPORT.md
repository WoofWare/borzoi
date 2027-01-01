# #2208: the whole-list check, after Codex round 1

**Commit:** `da2fc6bd8` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main` (`b52bd0975`). It answers Codex round 1, which reviewed the change as `02934f6e4` (my `468c4c149`). The report before this one is in this branch's history.

## What changed: `fcs-dump` numbers only what the check compares

Both findings were about the numbering, and I followed the suggested design.

**Which symbols get numbers.** The numbered declarations are:
- module-level values and functions;
- types, abbreviations included;
- union cases;
- constructors.

They are numbered in one pass over the project's records, before any use is numbered (`symbolNumbering`). A declaration F# calls the same as one already numbered takes that one's numbers.

**How a use is numbered.** A use is compared only with the declarations that one of its names could mean (`lookupNames`). Those names are:
- its own display and logical names;
- for a constructor, the names of its type;
- for a type, the names of each type its abbreviations name in turn.

So `type B = A`, `type A = T` gives `B`, `A` and `T`.

**Who gets no number.** Locals, parameters and members never get one. The per-file requests (`uses`, `file-batch`, `check-currencies`) don't use the numbers, so they print none (`SymbolNumbers` is null). On the Rust side, `ProjectUse` has one list, `symbols`, which may be empty. Empty is a record of nothing numbered, and the refusal rule treats it as another symbol.

**Finding 1 (`type D = C`).** `D()` is reached through `D`'s abbreviation chain.
- **A gap in my first version:** it followed one step only. Then `B 2` (with `type B = A`, `type A = T`) missed `B`'s number.
- **How it showed:** the new test failed on exactly that case. Now the chain is followed to the end.

**Finding 2 (speed).** Parameters are never compared now, so the 8,000 `x` parameters cost nothing. I didn't time it separately.

**The test.** `symbol-numbers-check` is a new `fcs-dump` subcommand.
- **What it prints:** for every use of a project, the numbers the lookup by name gives it, and the numbers a comparison of every pair gives it. The pairwise numbers come from `IsEffectivelySameAs` between the use and every numbered declaration.
- **The test that uses it:** `symbol_numbers_agree_with_a_comparison_of_every_pair` requires the two to agree on three projects:
  - abbreviations: of abbreviations, of a generic type, written with a path from another file, and used as constructors;
  - constructors: primary, explicit, a struct's, and a class with two;
  - generic types, union cases named like their type, and module values, used from a second file.
- **Teeth:** it also requires at least one use with one number and one with two.

**Your question, whether F# calls two symbols equal whose names have nothing in common except through an abbreviation.** Not on these projects: after the chain fix, every pairwise number was found by name.
- **What I didn't run:** the pairwise check on the corpus.
- **What I know of the corpus:** a text search finds five one-line abbreviations in the gate's projects. Three name a project type:
  - WoofWare.PawPrint's `IntrinsicMethodKey`;
  - WoofWare.Incremental's `int<stab>`;
  - WoofWare.Expect's `int<pos>`.

**On the corpus nothing moves.**
- **The gate:** 0 divergences, and the regenerated manifest is identical.
- **The outcomes:** 1,602 declarations, of which 1,309 are the same, 272 differ and 21 aren't compared.

## The 272 lists that differ, by reason

I classified each place a list misses by what the manifest records at that place:
- a `project-deferral` line gives the resolver's reason;
- a path ending in `.fsi` is a signature file;
- anything else is "other".

A list can miss places for several reasons.

| Why the place is missing | Lists missing only for this reason | Places, over all lists |
|---|---|---|
| The resolver declines qualified access (`qualified-access`) | 56 | 1,384 |
| The resolver records nothing there (`unrecorded`) | 39 | 222 |
| The resolver: unbound name | 7 | 103 |
| The resolver: shadowable type | 3 | 103 |
| The oracle's range is ambiguous | 5 | 9 |
| A use in a signature file (#2208) | 20 | 398 |
| Other: see below | 100 | 179 |
| More than one of these | 42 | |

Also, two listed places aren't uses ("not a use"), each in a list that misses places for other reasons too.

**"Other" is one shape.** All 179 places are qualified uses of a module's value in WoofWare.Incremental, such as `Scope.height`, `Cutoff.never` and `Bind.invariant`. The manifest records no deferral there, so the resolver gave those places something definite, yet the list leaves them out. I haven't found why. My guess is that the resolver records these values at the whole path (as it does for `NodeId.invariant`, #2483) and the references collector doesn't match that range. It's worth an issue.

**What the table doesn't separate out:** constructor calls. The manifest's lines don't say whether a missing use was a constructor call. Where the resolver deferred one, it's counted among the resolver's reasons.

## Mutations

Each mutation was applied, the named tests were run, and the file was restored.

| Mutation | Result |
|---|---|
| Follow one step of an abbreviation only | caught by the pairwise test (`A 1`, `B 2`, `new A(4)`) |
| A constructor not looked up by its type's names | caught by the pairwise test (every explicit constructor call) |
| Numbering shared across requests (earlier round) | caught by `fcs_dump_boundary` and `source_references` |
| (Earlier round) the other mutations | as before; `a_kind_the_check_does_not_know_is_an_error` still catches the unknown-kind one |

## Checks

All of these ran on `da2fc6bd8`.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 111 + 77 + 6 pass, the new test among them |
| Corpus gate, regenerated | 0 divergences; the manifest doesn't change |

After the push, main gained #2535, a generator change outside `corpus-diff` and `fcs-dump`. I didn't rebase onto it. I didn't run codex.
