# #2473 restart, round 8 (after Codex round 7)

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit on
`origin/main` `42082c8`; the commit id is the branch head. Round 7 found
no wrong name and nothing lost.

## Round 7's finding (the search for lenders)

`LentModules::of` no longer walks `file.descendants()`. It goes from
module declaration to module declaration: it starts at the file's
children and descends only into namespaces and modules, never into a
declaration's body. It reads a module's children only once its
attributes may open it. Each node it visits counts as building work
(`lent_module_work`).

- **Test:** `a_huge_expression_costs_the_search_for_lenders_nothing`, in
  the cost test's child process. A file of one array of 10 elements and
  one of 10,000 must cost the search the same. They do: 85 and 85.
- **Undo check:** a search that visits every node, as `descendants()`
  did, gives 85 against 50,035, and the test fails.
- **Product code:** only `LentModules::of` changed (+17 / −8). Nothing
  else did since round 7.

## Checks

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict sema rustdoc;
- the nearby groups: `self_opening_module_grid`, `lent_module_scaling`,
  `dotted_head_order_grid`, `tier_order_diff`,
  `project_and_library_module_grid`, `resolve_signatures` and the
  signature groups (131 tests);
- `resolution_ignores_the_recovery_reading`;
- `resolve-corpus` (no movement).

The full gate ran on the round-7 commit (see below). The repair changes
only how lenders are found, and the grids, which hold lenders in
signatures, headerless files, `module rec` and nested namespaces, show
the same tables.

---

# #2473 restart, before round 7

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`8c194cb`, on `origin/main` `42082c8` (#2620, #1981's step four). main
has moved once more since; I didn't rebase again.

## The rebase

- **It didn't touch the commit's product code.** Its diff under
  `crates/sema/src` and `crates/lsp/src` is line for line what it was
  before.
- The only conflicts were two adjacent lines, in `boundaries.tsv` and
  `tests/all/main.rs`, where #2620's `library_names_diff` and this
  commit's `lent_module_scaling` sit side by side. Both are kept, in
  sorted order.

## Round 6's finding (the cost test)

`lent_module_scaling` now also compares the whole project with the twin
that builds no table (`Twin::Plain`), in allocations and retained bytes.
So a cost the two table-building projects share no longer cancels out:
the kept twin alone would hide one. I planted a copy of the project's
whole table into each later file's prescan. The test then fails, for
example `modules+files`: retained bytes past the twin 10,256 → 443,428,
and allocations 6,523 → 110,667. Without the plant it passes.

## Figures against main

- **Pinned project corpus:** 26,716, today's main's figure (it was
  26,728 before #2620). No manifest line moved, so **0 of the answers
  change**.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,333 / 20,251, main's current figures, with
  no manifest movement.

## Checks

On `8c194cb`, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,379 tests);
- `cargo test -p borzoi` (2,155 tests);
- the four sweeps;
- the project corpus.

---

# #2473 restart, round 6

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`12bbe7d`, on `origin/main` `71dcd6d`. As you asked, it isn't rebased, so
the #1981 parts can land first. It answers Codex round 5, which found
nothing wrong in what we answer.

## The findings

1. **The spellings property now asks F#.** Every lent head gets every
   library-shared form and all 18 forms. Each spelling is a separate use on
   a line of its own. The spellings are plain, in backticks, with the
   number of type parameters, and for an operator or active pattern in
   parentheses (`Array.(+)`) and by its compiled name. Each appears in
   every context: an expression, a type (with its type arguments), a
   pattern with and without an argument, and a nested module's value.
   - A line our parser refuses isn't written (for example `(x: Array.(+))`).
   - FCS checks the rest. A use is valid where FCS reports no error on its
     line; `FileUses::error_lines` now keeps each error's line.
   - Only valid uses are graded against FCS, and none may get a library
     answer.
   - The test asserts that each kind of declaration FCS records had a valid
     use graded: active-pattern case, field, member, module, type and union
     case. That's 980 valid uses of 2,830.
   - Undoing both of round 5's parts gives wrong answers there.
2. **A broken lender is settled before its names are read.** `broken` is
   looked at first, so a broken file's names are never collected.

## Figures against main

- **Project corpus:** 26,728, main's.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.

## Checks

On `12bbe7d`, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,354 tests);
- the four sweeps;
- the project corpus.

---

# #2473 restart, round 5

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`6e4c014`, on `origin/main` `71dcd6d`. It answers Codex round 4 of the
restart: two names we missed (`op_Nil`, ``` ``T`1`` ```).

## What changed

- **The question is closed.** The set is asked only about a plain next
  name: letters, digits, `_` and `'`, not `op_…`. Any other spelling
  under a lent head gets no library answer, whatever the set says. This
  is in `auto_open_may_lend_module`.
- **The set is right by itself.** An operator-named union case, `([])` or
  `(::)`, is listed by its compiled name (`op_Nil`, `op_ColonColon`), as
  `type_case_names` does.
- **Tests:**
  - `other_spellings_of_a_lent_name_get_no_library_answer`: a lent `List`
    with `([])` and `(::)`, and a lent `Generic` with `List<'a>`. The
    probes are `List.op_Nil`, `List.op_ColonColon (1, List.op_Nil)` and
    `Generic.``List`1``<int>()` after `open System.Collections`. FCS
    accepts the program; every answer agrees with FCS and none is a
    library's.
  - `no_spelling_of_a_lent_name_gets_a_library_answer`: lent modules
    under ten heads a library shares (`List`, `Array`, `Seq`, `Option`,
    `Map`, `Set`, `String`, `Result`, `Operators`, `Generic`). Each holds
    every library-shared form (`map`, `length`, `ofList`, `([])`/`(::)`,
    `List<'a>`, `Dictionary<'a,'b>`, `(+)`) and three of the 18 forms. For
    every spelling of every name FCS defines directly in them, our answer
    is never a library's. That's 257 spellings: plain, in backticks, with
    the number of type parameters, and an operator's compiled name.
- **Undo checks:** each part alone closes every spelling we know of.
  Without both, the first test gives 2 wrong answers and the property 4
  (`List.op_Nil`, `List.op_ColonColon`). The ``` ``List`1`` ``` spelling
  gave no wrong answer even before: the type path declines a spelled arity.

## The fresh reviewer (one more spelling)

It found none. Every name F# finds directly in `A` for `A.b` is either not
plain, or an identifier written in `A`'s own declarations, spelled by the
same `id_text` on both sides. It cited FCS's tables (`AllValsByLogicalName`,
`TypesByAccessNames`, `ExceptionDefinitionsByDemangledName`,
`ModulesAndNamespacesByDemangledName`). It also raised a lead outside the
question: a pattern whose library head is only a module, such as
`Patterns.Call`. **I checked it against FCS:** a lent `Patterns` with
`(|Call|_|)` after `open Microsoft.FSharp.Quotations`, with `match x with
Patterns.Call y` and `match e with Patterns.Value (v, _)`. FCS accepts
it, and we give no answer for either path, so there is no wrong answer.
Record fields `{ A.b = … }` never commit to a library field, by its
reading.

## Figures against main

- **Project corpus:** 26,728, main's.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.

The plain-name rule cost nothing there.

## Checks

On the commit before the last rebase, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,353 tests);
- the four sweeps;
- the project corpus.

After rebasing onto `71dcd6d`, these passed:

- workspace clippy;
- the five affected groups.

No LSP code changed this round.

---

# #2473 restart, round 4

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`b099a79`, on `origin/main` `a8aefb1`. It answers Codex round 3 of the
restart. That round found no wrong answer.

## Round 3's findings

1. **Punctuation in brackets counted as an unreadable operator.** The
   parser writes a declared operator's name as a single identifier token
   inside a `LONG_IDENT`, even `( .. .. )`. So the scan now goes by the
   node: a token inside a name that isn't an identifier, parenthesis or
   dot makes the module "any name". Punctuation anywhere else names
   nothing.
   - **Must-answer cells:** the grids' lent `Array` (and its signature)
     gains `let shapes (_, _) () (_: int) ([]: int list) ([||]: int array)
     = 0`, and `Array.length` stays must-answer everywhere but behind a
     signature.
   - **Not added:** `{| |}` as a parameter. F# has no anonymous-record
     patterns, and our parser refuses it too, so it's no valid cell.
   - **Undo check:** the previous commit's scan fails those cells
     (`TopLevel/ArrayLength`, `Opened/…`, `SameFile/…`, `NotOpened/…`).
   - The 17 moved lines of `self_opening_module_grid.txt` are FCS byte
     offsets shifted by the new line; every verdict is unchanged.
2. **The property missed two forms.** `fcs_module_names` now reads FCS's
   declaring path and logical name, without parentheses, so it takes in
   `(+.)` and `(|A|_|)`. An active pattern's cases, which FCS records
   without a path, count where they lie inside their pattern's name.
   - Each of the 18 forms now lists the names it declares, and the test
     asserts that each form reached the comparison with all of them.
   - **One exception:** a module abbreviation, which FCS records nowhere
     under its module. We list its name anyway, and
     `a_lent_module_holds_what_it_spells` now asserts that.
   - **Undo check:** no longer listing an operator's spelling fails the
     property (`+.` missing in three modules).

## Figures against main

- **Project corpus:** 26,728, main's.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.

No answer moved this round.

## Checks

On `b099a79`, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,351 tests);
- the four sweeps;
- the project corpus.

This round changed no LSP code. Round 3's LSP run passed, with 2,116 tests.

---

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
