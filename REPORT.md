# #1996, round 6: two tests checked by place

The commit is `913abd7` on `claude/library-module-before-own-type-1996`, one commit on `origin/main` `39acbb9`. It starts from your `627e7ad`, which added the `boundaries.tsv` row, and changes only two tests.

## Round 6

1. **The counting test** (`the_module_question_searches_once_per_pair_of_names`) now finds each of the 500 `T.UCaseN` uses by its place, and checks that it names the declaration of its own case.
   - Mutation: the module question answers "yes" for the eight-byte names `UCase100` to `UCase499`, so 400 of the uses decline. The test then fails at `T.UCase100`, where the old count passed.
2. **The qualifier loop** in `each_scenario_agrees_with_fcs`:
   - A qualifier that we answer must name what FCS records at the same place.
   - `Unresolved` fails.
   - Only a real decline passes otherwise.
   - Four scenarios answer a qualifier, and each matches FCS: `case-argument`, `function-parameter`, `no-module` and `pattern-case`. Six decline one.
   - Mistakes injected into the answers the loop reads, one at a time:
     - every answered qualifier made `Unresolved`: 4 failures;
     - every answered qualifier pointed at another of the file's declarations: 2 failures. Only 2 scenarios had another declaration earlier in the file to point at.

**Checks on `913abd7`**, all passed:

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| workspace clippy | ok |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | ok |
| `cargo test -p borzoi-sema` | ok: 1933 integration and 377 unit tests |

No other checks were rerun, because only tests changed.

## Round 4

1. **Time with many different names.** Each assembly that we read now has a set of every run of one to four bytes in its string table. It is built the first time it's needed, and its clones share it.
   - A name of up to four bytes is in the table exactly when it is in the set, so it needs no search.
   - A longer name can be in the table only if each of its four-byte runs is in the set, because each of them is a run of the string it occurs in. Otherwise we answer "absent" without searching; if all of them are, we search as before.
   - The property test `the_pieces_never_miss_a_name_the_search_finds` checks both claims against the search, over a small alphabet that includes `|`, a backtick, `_` and a two-byte `é`.
   - The counting test now has a second case: 500 different `T.UCaseN` that the assembly doesn't mention, which **search 0 times**, and each is answered with the file's case.
   - Mutations:
     - with the filter off, that case searches 500 times and fails;
     - with the four-byte answer broken, the property test fails.
     - The property test's failure left a seed in `crates/sema/proptest-regressions/assembly_env/existence.txt`. The repo commits those files, so it is in the commit.
   - Release build, with FSharp.Core and FSharp.Compiler.Service referenced:
     - FSharp.Core: 5,257 strings, 297 KB of text, 18,183 pieces (about 250 KB).
     - FSharp.Compiler.Service: 27,909 strings, 1.1 MB, 56,363 pieces (about 500 KB).
     - A file of 500 different `List.UCaseN`: 35 ms on the first run, which includes building both sets, then 6 ms, against 5 ms for `Liss.UCaseN`. Codex measured 250 to 278 ms before.
   - The sets aren't put in the cache. They take about 30 ms to build, and the LSP holds the env behind an `Arc`, so they are built once per env, not per edit. The first analysis after a project loads pays those 30 ms.
2. **The scenario loop** in `each_scenario_agrees_with_fcs` now looks only at proper parts of the path. The whole path is graded just above it, where a commit to the module's `Leaf` is right. Its manifest didn't move.

I looked once more for anything slow, and found nothing else:
- the memo is per file walk;
- each question asks each read assembly's module names (a hash set) before anything else;
- the check runs only at the places listed below.

## What the change claims (unchanged since round 3)


- Where we would answer an expression `A.B` from a type of the project, we now give no answer if a referenced F# assembly whose signature data we read declares a module that source could call `A`, and its string table contains `B`.
- The check covers these places:
  - a same-file union case or static member;
  - an earlier file's union case, also through a module alias;
  - an earlier file's case past an opened project module;
  - a same-file module-qualified case;
  - the arguments of a pattern head that the walk can't identify.
- **The limit, stated plainly:** if we haven't read the library at all, or couldn't read its index or signature, we still answer with the file's own type, as main does. That is #2460. Both the commit message and `crates/sema/AGENTS.md` say so.

Removed, as you asked:
- `modules_unknowable`, `mark_assembly_unread` and `ModuleTake` (`mark_unknowable` is back, and the module test returns a `bool`);
- the `IncompleteAssemblies` branch and the later second check;
- the three tests;
- the changes to the three fixtures that had no references.

The four lines in `xml_doc_source_projects.txt` did not come back on regeneration: `Layout.Default` and `Layout.Custom` still decline through a module in an assembly we read.

Kept:
- the string table in `PickleLayer::Read`, and cache schema 6;
- the cache test with both of its questions;
- both grids and the scenarios.

## Figures

- **The reviewer's findings, confirmed:**
  - `opened_module_head_grid`, its scenarios and `dotted_head_order_grid` pass unchanged from round 2.
  - `unread_reference_table` differs from main in six rows, all `{alone,unrelated}/nested_type/{after_open,nested_open_use_after,no_open}/dotted_head/use`. Each goes from `agrees` to declined with the reference read.
- **Project corpus, everything read:**
  - project matches 18485, against main's 18489;
  - assembly matches 8244;
  - 0 divergences, and 0 handler divergences.
  - `project_corpus.txt` differs from main by exactly four added lines: `Layout.Default`, `Layout.Custom` and their two `Layout` qualifiers in PawPrint's `TypeInfo.fs`.
  - The four RuntimeProvided find-references lines that round 2 removed are back, as on main.
- **One reference unread** (both marks applied in `semantic.rs`, branch against main):
  - branch 15086, main 15090;
  - the manifests differ only by those same four `Layout` lines, which decline through an assembly that was read;
  - no other answer, explanation or handler line moves.
- **Cache:** the string tables add 1.7 MB (3.8%) across the six corpus projects. This figure is from round 2; the table is unchanged since.
- `generator_metrics.txt` gains the 14 census keys for the new cause.

## Checks

**Round 4**, on `8c8781b` after the rebase onto `39acbb9`, all passed:
- fmt;
- workspace clippy;
- featureless clippy for sema and assembly;
- strict rustdoc for sema, assembly and lsp, with all features and without;
- the tests:

| Tests | Result |
|---|---|
| `cargo test -p borzoi-assembly` | ok |
| `cargo test -p borzoi-sema` | ok: 1933 integration and 377 unit tests |
| `assembly_cache_project_e2e` | ok |
| `project-corpus-gate.sh resolution` | ok: 18485 project and 8244 assembly matches, 0 divergences |

**Not rerun in round 4:**
- the lsp tests;
- the sema and lsp sweeps;
- the other steps of the project gate.

Round 4 changes only the speed of a question that answers the same as before, and two tests.

**Round 3**, on `7fcb15a`, all of these passed:
- `cargo fmt --check`;
- workspace clippy with all features;
- featureless lib clippy for sema and assembly;
- strict rustdoc for sema, assembly and lsp with all features, and for sema and assembly without features;
- the tests:

| Tests | Result |
|---|---|
| `cargo test -p borzoi-assembly` | ok |
| `cargo test -p borzoi-sema` | ok |
| `cargo test -p borzoi` | ok |
| `corpus-sweeps.sh sema lsp` | ok |

`project-corpus-gate.sh`, every step, outside nix: only `resolution` failed, on the four RuntimeProvided lines coming back. I regenerated that step, and the rerun passed.

I then rebased onto `9dddaa8`, which brings in a cst inline-IL fix and the print corpus, and no sema or lsp code. There was no conflict. fmt and workspace clippy pass on the rebased commit. **I didn't rerun the tests or sweeps after the rebase.**

No codex, as the brief says.
