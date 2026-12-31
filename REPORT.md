# #2208: check find-references' whole lists against F#'s own symbol equality

**Commit:** `468c4c149` on `claude/whole-lists-by-fsharp-equality-2208`. It is one commit on `origin/main` (`ee4d0671a`).

- **Scope:** a test gate only. It adds a check to `corpus-diff`, tests and pinned answers, and makes `tools/fcs-dump` print `SymbolNumbers`. It doesn't change what the server answers.
- **History:** this is the restart of `claude/parked-references-by-links-2208`, which reached round 5 with a real defect. It narrows the claim as the independent design review proposed: one symbol is whatever `FSharpSymbol.IsEffectivelySameAs` says. Only module-level values and functions, types and union cases are compared.
- **Not here:** 2208a (refusing lists for symbols with a signature) waits, as asked.

## What the check does

1. **What is checked.** For each compared symbol declared in an implementation file, it asks find-references at the declaration, without the declaration, and compares the list with every record F# counts as the same symbol.
2. **How symbols are numbered.** `fcs-dump` numbers symbols by F#'s equality, bucketed by `GetEffectivelySameAsHash`.
   - Each record carries the numbers of every symbol it equals.
   - The equality isn't transitive. A constructor group `T 3` equals both `T` and the constructor's own value, which aren't equal to each other. So a record can carry several numbers, and it then counts as a record of each.
3. **Which kinds are compared.** One exhaustive function, `kind_of`, decides. A kind it doesn't know fails the run.
4. **What is refused.** A symbol is refused (`not compared: <why>`) when a record at or declared at its declaration is of another symbol, of several, or of another kind, or when its own records include another kind or carry several numbers.
5. **Matching.** Matching is unchanged from the parked branch.

**A deviation from the brief.** The brief said a record that equals two numbered symbols should fail the run. Because of the constructor case above, that happens on ordinary code: 22 records on the corpus, all constructor calls. So `fcs-dump` records every number instead, and the check refuses each symbol involved.

## What changed since the version I last described

**1. A bug in `fcs-dump`'s numbering, found by two existing tests.**
- **The bug:** the numbering was one global table, cleared only by the whole-project dump. A resident oracle child therefore numbered a request's symbols starting from where its previous request left off.
- **What caught it:** two tests failed.
  - `fcs_dump_boundary::every_hostile_project_is_answered_as_a_fresh_oracle_answers_it`. The resident child answered `SymbolNumbers` 4–9 where a fresh child answered 1–6.
  - `source_references::source_references_equal_compiled_dlls_on_generated_graphs`, with 404 against 439.
- **I misread it at first.** On the first run the disk was full, and I put the failures down to that. They failed again with space free.
- **The fix:** `newSymbolNumbering ()` makes a numbering for each request, which every caller of `projectSymbolUse` and `currencyUse` takes as an argument. There is no global state left to reset.
- **The fix moved nothing.** The gate's answers and the manifest are the same as before it.

**2. A unit test for the unknown-kind guard.** `a_kind_the_check_does_not_know_is_an_error` (see the mutations below).

**3. Three intra-doc links unlinked.** The public module docs linked to the private `kind_of` and `Kind`. Those links failed `cargo doc -D warnings` without `--document-private-items`, so they are now plain code spans.

**4. Rebased onto today's main.** Against the base that the earlier corpus figures were taken on, seven manifest lines are new, all in WoofWare.PawPrint.Domain `TypeInfo.fs`:
- **What moved:** `Layout` (48), `Default` (49) and `Custom` (50) are now `differs`. The list misses the uses at `TypeInfo.fs:393` and `:395` (`Layout.Default`, `Layout.Custom`).
- **Why:** since #2478 (#1996), the resolver declines `Layout.Default` and `Layout.Custom` there, because `Layout` contends with a library module head (`assembly_module_head_contends`). The server's references list then leaves them out.
- **What it means:** the check reports the list as different from F#'s, which is what it is for. That is a finding about the server, not a fault in the check.

## On the corpus

There are 0 divergences, and 1,602 declarations were compared or refused:

| Outcome | Declarations |
|---|---|
| Same | 1,309 |
| Differing | 272 |
| Not compared | 21 |

Before the rebase, 1,312 were the same and 269 differed; the three `TypeInfo.fs` declarations above account for the difference.

## Mutations

Each mutation was applied to the commit, the named tests were run, and the file was restored. The integration test is `every_symbol_has_one_pinned_outcome`.

| Mutation | Result |
|---|---|
| A module-level value's kind is taken as outside the claim (`kind_of`) | caught by the integration test |
| `fcs-dump` gives only the first equal symbol's number | caught by the integration test |
| `fcs-dump` numbering shared across requests again | caught by the two tests above |
| An unknown kind taken as outside the claim instead of failing | survived; caught after adding `a_kind_the_check_does_not_know_is_an_error` |
| Drop "carries several numbers" from the refusal | survives the tests and the corpus |
| File a record under its first number only | survives the tests and the corpus |

**Why the last two survive.** I ran the corpus with both applied, and no manifest line moved. A temporary probe counted the records that carry several numbers: there are 22 on the corpus, and every one is a constructor call (`is_constructor`).
- `kind_of` puts a constructor's records outside the claim.
- A type whose records include one is already refused as "another kind".
- So with today's FCS, neither clause decides any outcome.

I kept both, as refusals for a bridge of a compared kind if F# ever has one. That is cheap, and it can only refuse more.

## The independent review

One subagent got the commit and the issue, but not my reasoning, and was asked to break it. It found no way for the check to say `same` for a wrong list, no panic on real input, and no way to hide a moved manifest line. It raised three soundness-neutral weak points. I haven't changed the commit for them.

1. **The numbering is "equal to the first symbol given the number", not "equal to the declaration".** A bridging record numbered before both of the symbols it bridges merges them under one number, with no record carrying two.
   - **Why it's safe today:** in `ItemsAreEffectivelyEqual` (`NameResolution.fs:2205-2282`), the only bridges are constructor groups and named-argument items, and neither kind is compared. So the "another kind" rule refuses, not the several-numbers rule that the doc names.
   - **The risk:** a future bridge of a compared kind would merge two symbols silently. This matches the mutation finding above.
2. **The unknown-kind guard can't fire on real input.** `fcs-dump`'s `symbolKind` maps every unlisted symbol class to `null`, and `kind_of` treats a missing kind as outside the claim.
   - **Effect:** a new class of symbol is refused, not reported. That is sound but quiet.
   - **What the new unit test does and doesn't show:** it holds the Rust side to a strict match. The exhaustiveness on the F# side is only nominal.
3. **The per-file count pins how many declarations were looked at, not which.** One symbol leaving the check while another joins it in the same file would move no line. It needs two moves at once.

## Checks

All of these ran on `468c4c149`, except fmt and the lint job, which ran just before the rebase onto `ee4d0671a` (#2188).

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | pass |
| Lint job (`hostile::`, manifest tests) | 91 pass |
| `borzoi-corpus-diff` tests, ignored included | 111 + 75 + 6 pass |
| Corpus gate, exact manifest | 0 divergences; the manifest doesn't move |

None of the `#[ignore]`d sweeps in `tools/ci/corpus-sweeps.sh` belong to `corpus-diff`, and no other crate changed. I didn't run codex.
