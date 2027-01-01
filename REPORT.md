# #2473 restart, round 3

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`deed570`, on `origin/main` `118bc97`. It answers Codex round 2 of the
restart.

## The findings

1. **Count every identifier but an expression's.** `spelled_names` now
   reads types and attributes too, so `type R = Now` lends `Now`. It still
   leaves out two things F# provably can't bind:
   - an expression;
   - the inside of a module nested in the lent one. Its name counts, but F#
     reads only a module's direct declarations
     (`ResolveExprLongIdentInModuleOrNamespace`), and the grids'
     must-answer `Array.length` cells hold that.

   **Property:** 60 generated lent modules, each a seeded choice of 18
   declaration forms (among them `type R = Now`, unions, records,
   exceptions, classes, enums, abbreviations, active patterns, an operator,
   a literal, a module abbreviation, plain and `[<AutoOpen>]` nested
   modules, and a `[<RequireQualifiedAccess>]` union). FCS checks them, and
   every name FCS defines directly in each must be in our set. Putting back
   the skip of types and attributes fails four modules (`Now<k>` missing).
2. **Ask the parse, not the tree.** `SyntaxRecovery::Unretained` is now
   `Unretained { recovered }`, and `parse_recovered()` answers the same for
   every reading of one parse. The lender check reads only that, so
   resolution still never reads the reading.
   - `without_inference` takes the parse. The LSP's resolution-only
     handlers and `resolve_alone` pass theirs.
   - The bare-`ImplFile` entry points have no parse, so they say
     "may have recovered".
   - The broken-lender test adds a `let` with no body and a list with no
     `]`, in both readings. The tree-only check fails the first.
3. **Count the work, not instructions.** Under `test-support`, sema counts
   lent-module work (`test_support::lent_module_work`):
   - **building:** elements a lent module's scan reads, and names a merge
     takes in;
   - **lookups:** tables a dotted name asks.

   These counts are the same on every machine, so the test runs on Linux.
   Building is bounded by the growth of the lent modules' text or of the
   lenders' file, and lookups by that of the lenders' file or of the uses.
   Allocations and retained bytes are still bounded past the twins. Undo
   check: a lookup that scans the table fails `modules+uses` (160 → 10,240).

## Figures against main (after 1)

- **Pinned project corpus:** 26,728 both with this change and on main
  (`3605cf1`). So no right answer goes and no wrong one goes there.
- **`resolve-corpus`:** 22,894 matches, main's.
- **`infer-corpus-dump`:** 25,404 / 20,275 commits, main's.
- **Grids, unchanged since round 2:**
  - `dotted_head_order_grid` and `tier_order_diff`: 32 wrong answers go
    (30 + 2) and 4 right ones;
  - `project_and_library_module_grid`: all 15 known `#2473` wrong answers
    go, and 2 right ones where the library is opened after the lender.

  Counting the extra names moved no manifest line.

## Checks

On the commit before the last rebase, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,349 tests);
- `cargo test -p borzoi` (2,116 tests; this round changes LSP handlers);
- the four sweeps;
- the project corpus.

After rebasing onto `118bc97`, these passed:

- workspace clippy;
- the five affected groups.

## Still open

Main's project-module paths never ask the table (from the earlier
independent review). Worth an issue.
