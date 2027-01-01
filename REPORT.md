# #2473 restart, round 2

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`415be3d`, on `origin/main` `0b2463e`. This restarts
`claude/own-modules-that-open-themselves-2473` (five rounds) and answers
Codex round 1 of the restart.

## The findings

1. **A missed name (`|Active|_|`).** `lent_by`'s collectors are replaced by
   a scan of what a lent module spells (`spelled_names`), as in
   `signature-opens`. It lists:
   - every identifier outside an expression, a type, an attribute or a
     module nested in it (whose name alone counts: F# reads nothing inside);
   - an active pattern's name, whole (`|A|_|` and `(|A|_|)`) and by each
     case;
   - an operator by its spelling and its compiled name (`+.`,
     `op_PlusDot`).

   A name it can't put into words makes the module "any name": an operator
   of several tokens, or a backticked active-pattern name (``|A||B|``).
   The backticked check covers only names starting with `|`: ``length|width``
   is a plain name, and the grid's must-answer `Array.length` depends on that.
   - **Tests:** the FCS names check now requires every FCS name to be
     listed (a superset). A new test, `a_lent_module_holds_what_it_spells`,
     covers the active pattern, the operator, a nested module (whose inside
     isn't listed) and a backticked banana (any).
   - **Cost on the gate's projects:** none. 26,728 answers, today's main's
     figure; main itself dropped one since round 1.
2. **The scaling twin.** Building and lookups are now measured apart,
   each against its own twin:
   - **Building:** resolving the lenders' file, past a twin whose lenders
     aren't `[<AutoOpen>]`, so build no table.
   - **Lookups:** resolving the whole project, past a twin whose lenders
     lend `Kept<j>`: the same tables, so only the uses differ.

   Subtracting building from the whole isn't possible: resolving the
   lenders' file alone allocates more than the whole project does, even
   after a warming run. Run against the old branch's code (applied to
   today's main), it fails on 19 lookup measures, for example
   `lenders+names` 95 → 51,135 allocations. The new code passes.
3. **The recovery promise.** `LentModules::of` no longer takes the recovery
   record. The tree says whether the file recovered: any ERROR node, or an
   ERROR token over text. Clean trees hold zero-width ERROR tokens from the
   lex filter; a recovery such as `(1 +` leaves an empty ERROR node.
   `resolution_ignores_the_recovery_reading` now holds a lender, whole and
   broken, and passes. The broken-lender test checks both readings.
4. **`boundaries.tsv`:** a row for `lent_module_scaling`.

## Also

- **The independent reviewer's other finding** (main's own project-module
  paths never ask the table) is still open. Worth an issue.
- **A new grid on main (#2476), `project_and_library_module_grid`,**
  pinned 15 known wrong answers tagged `#2473`. This change removes all 15
  (9 cells), so its list is empty now. Its manifest moves in 35 lines:
  - 9 wrong answers go;
  - 2 right answers go, where the library is opened after the lender (the
    known shape: the check ignores the order of opens);
  - 24 cells declined already and now name this check.

  In `dotted_head_order_grid`, 30 wrong answers and 4 right ones go, and
  166 lines only change the reason they decline.
- **My mistake during the rebase:** a script pushed mid-rebase and left this
  branch at main's `e8f9318` for about an hour. It's fixed by this push. I
  now check the rebase's result before pushing.

## Figures against main

- **Project corpus:** 26,728, the same as main at `0b2463e`.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.

## Checks

The full gate passed before the last two rebases. One test failed on the
rebase onto `e8f9318`: `project_and_library_module_grid`'s known-wrong list,
fixed as above. The gate covers:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,341 tests);
- the four sweeps;
- `project-corpus-gate.sh resolution`.

On `415be3d`, these passed:

- workspace clippy;
- the six affected groups;
- `resolve-corpus` and `infer-corpus-dump`;
- the project corpus.

Left to CI: `cargo test -p borzoi`, the other sweeps, and macOS
instructions.
