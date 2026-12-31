# 2e, after Codex round 5: three test and doc fixes

**Commit:** `6f9900be3` on `claude/fsyacc-units-2e`. It's one commit on `origin/main` `9dddaa8f7`, and it replaces `6b50f91b0`.
`units` itself is unchanged. The round's changes are in four files: `fsyacc_units.rs`, `fcs_record_stack_bound.rs`, `fsyacc/mod.rs`, and the module doc in `units.rs`.
There was no subagent, as you asked.

## 1. The long-run test now reaches the productions it names

Codex was right. The old sources went through production 140 (`moduleDefnOrDirective topSeparators moduleDefnsOrExpr`), not 139 or 143. The leading-`;;` source reduced no `topSeparators` at all.

Each run now names its recursive production. The test asserts that the production is reduced at least N−2 times in `run.events` (N = 5,000), as well as the count of declarations:

| Source | Production it checks | Declarations |
|---|---|---|
| `"open A ".repeat(N)` | 139 `moduleDefnOrDirective moduleDefns` | N `open`s |
| `"open A\n".repeat(N)` | 140 `moduleDefnOrDirective topSeparators moduleDefnsOrExpr` | N `open`s |
| `"#r \"a\" ".repeat(N)` | 139 | N `#r`s |
| `"1;;\n".repeat(N)` | `moduleDefnsOrExpr: opt_attributes opt_access declExpr topSeparators moduleDefnsOrExpr` | N `Expr`s |
| `"let x = 1\n [<A>]\n".repeat(N)` + `let y = 1` | 143 `error topSeparators moduleDefnsOrExpr` | N+1 `let`s |
| `"namespace A\n".repeat(N)` | `fileNamespaceImpl fileNamespaceImplList` | N namespaces |
| `open A`, then N × `;;\n`, then `open B` | `topSeparators` (counted directly) | 2 `open`s |

I checked this against the old recursive walker (`1637d5441`'s `units.rs`): the test overflows its stack, as before.

## 1b. Every one of the 48 rows is reached, or listed with the reason

There's a new test, `every_row_is_reached_by_a_compared_source`.
- It runs 27 short sources. Each must have a verdict from F#, and its declarations must equal F#'s exactly.
- It collects the family productions they reduce.
- It asserts that those, plus two listed rows, make all 48.

The two listed rows are the ones no source reaches. They are each asserted not to be reached by the sources, and the existing direct-terminal test checks them:
- `moduleDefn: opt_attributes opt_access doBinding` (the lex filter always turns a raw `DO` into `ODO`);
- `namedModuleDefnBlock: path` (the lex filter always inserts the offside block after `=`).

To find the sources, I searched the tables for which states reach each production, and then wrote a source for each.
- Every family production is reducible in some state.
- The three error rows inside module blocks (`OBLOCKBEGIN error oblockend` and the `begin … error … end` forms) are reached by `# open open`, and F# agrees on each.
- In `MODULE IDENT = OBLOCKBEGIN … OBLOCKEND` with a stray `)`, those rows are shadowed by `opt_attributes error`, which is why the earlier `)` sources missed them.

This also covers last round's gap 2: "nothing compares `module M = begin … end` bodies or `OBLOCKBEGIN error oblockend`".

## 2. The abbreviation reader is in the deep-stack probe

The recovery stage of `fcs_record_stack_bound::probe_child` now runs `fcs_abbreviation_paths` on the same deep record, next to `grade`. The module doc says so.
The probe passes, and its manifest didn't move.

## 3. The doc link in `fsyacc/mod.rs`

``[`units`]`` is now `` `units` ``. Strict rustdoc is clean for borzoi-cst with each of `--features fsyacc-reference`, `fsyacc-engine` and `fsyacc-units` on alone, as well as with all features and with none.

## The module doc on actions that raise

`units.rs`'s module doc now says:
- the replay runs none of F#'s actions;
- so where an action raises, F# pops to a state that shifts `error` and skips tokens, while the replay carries on;
- the places this can happen: the family's own raises (pars.fsy:1162, 1361–1366, 1370), helpers outside the family, and `PostParseModuleImpl` after the parse;
- "nothing here rules it out: the tests measure it, and over the corpus files that F# rejects, 0.83% differ (`fsyacc_units_over_the_corpus`)".

The commit message says the same in one sentence, and mentions the row-coverage test.

## Checks, all on `6f9900be3`

All of these pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`;
- featureless `cargo clippy -p borzoi-cst --lib -- -D warnings`;
- strict rustdoc for cst, with all features, with none, and with each fsyacc feature alone;
- `cargo test -p borzoi-cst --all-features`: 1,374 and 4,352 passed (one more, the coverage test), plus the 17 doc tests. This includes `fcs_record_stack_bound`;
- `tools/ci/corpus-sweeps.sh cst`. Its corpus figures are unchanged: 724 compared, 3 differing, 3 more only in a start, 1 declined;
- `tools/cst-grid-base.sh 9dddaa8f7`, in its own target folder.

No manifest moved, and the tree was clean after the gate.

To see the tests fail:
- with the old walker, the long-run test overflows its stack;
- before the fix, the coverage test failed on its first draft when one row (`typeKeyword tyconDefn tyconDefnList`) had no source, so it does catch a missing row.

## Not checked

- The sema and lsp tests, and `project-corpus-gate.sh`. The change is test-only behind `fsyacc-units`.
- `boundaries.tsv` is unchanged this round, so I didn't rerun the oracle-harness tests.

## Follow-ups

You said you'll add these to #2244: declining on raises, accepted files, and the start rules. Last round's list is otherwise unchanged.

I'm stopping here and waiting for you.
