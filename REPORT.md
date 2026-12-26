# 1474r: find-references lists the left of `x = v` under a bare function or value

Branch `claude/equality-arguments-of-bare-functions-1474r`, one commit on `origin/main` `55629dd` (#2163, merged): **`b6d1d2b85b184e10a6ded3e36d72c51dcc81f3e8`**.

This is a **restart** of `claude/equality-arguments-are-uses-1474b`, which took five review rounds. It was built from `58ede1d` up, with no code taken from 1474b except the 630-cell grid's generator.

## Review round 2: what changed

Starting point: `refs/reviews/claude/equality-arguments-of-bare-functions-1474r/2`'s parent, `e17bf31`, with your credit lines kept, rebased onto today's `origin/main` `8b90ee6` without conflict (`4e953e6`). One commit, amended: **`cdb9818`** (on `origin/main` `8b90ee6`).

### P2: the lookup, simpler (`references.rs:835`)

The binary search, the index of first items and the `item_def` fallback are gone. `ProjectLabels::exported` is one map per request, from exported `ItemId` to whether its definition is a function or value.
- It is built in one pass over every file's `exports()`, the first time a head from another file has a label.
- An export whose `ExportedItem::def()` is `None` is left out. That is a signature-derived export, whose def is the `.fsi`'s, and the public API cannot follow it without `item_def`'s search from the first file. Such a head is unproved, so its label is left out, as on `main`.
- Same-file heads still go through `ResolvedFile::resolved_def`.

**What this loses against round 1:** a function exported through an `.fsi`, called bare with a label from a later file, is no longer listed. Round 1 followed it through `item_def`. It is the same as `main`, and pinned by `a_head_exported_through_a_signature_is_not_proved`. The grids have no `.fsi`, so their answers do not move for it.

The cost counters are now `label_head_steps` and `label_export_entries` (entries visited). `label_item_lookups` and `label_files_examined` are gone.

| Chain of n implementation files, labelled | n = 4 | n = 32 |
|---|---|---|
| this commit, no signatures: entries visited | 10 | 94 |
| this commit, an `.fsi` per file: entries visited | 14 | 126 |
| `e17bf31`, no signatures: files examined | 11 | 188 |
| `e17bf31`, an `.fsi` per file: files examined | 24 | **1181** |

The `e17bf31` row was measured with its own counters, by a scratch test printing them for the same family on its `references.rs`. Unlabelled, this commit visits no entry.

The tests:
- `other_files_heads_cost_one_pass_over_the_exports` covers n = 4 and 32, with and without an `.fsi` per file, labelled and not. It asserts one step per application, and exactly the project's exports visited once (`1 + 3(n−1)`, plus `n` signature exports) where a call is labelled, and 0 where none is.
- `a_curried_call_costs_one_step_per_application` asserts no entry visited, because `f` is the file's own.

### P3: optional labels (`references.rs:702`)

`ambiguous_argument_label` now says whether a label is optional. The spine walk puts optional labels in the ranges whatever the head. Only `name = value` labels wait for the head.

**Other shapes `main` excludes for a reason other than the head:** the filter's only other exclusions are an explicit construction's arguments (`New`) and an object expression's (`ObjExpr`), which never depend on a head. The `on` wrapper and an infix operator's right side are exemptions, not exclusions.

New cells:
- **Main grid (now 650 cells):**
  - `g`, `g2`, `lf`, `p` with `(?x = v)`;
  - `new T(x = v)` and `{ new Ob(x = v) with override _.M() = true }` under each of the 8 trivia variants. `Ob` is a new class in the prelude.
- **Constructs (32):** `g (?x = v)` and `M.g (?x = v)`.
- **Competition (93):** every competition cell also calls `B (?x = v)`.

FCS rejects every optional label under a function, so `grade` now checks, before it reads FCS, that an optional label is never listed from the binder and that its cursor lists nothing. The competition grid asserts that the optional cells are exactly its rejected ones.

**Same answers otherwise.** I recorded every cell's lists into scratch copies, from the binder and from the label, under this commit's grid, with `4e953e6`'s handler and with this commit's. **They differ in exactly 19 cells, all optional labels.** There `4e953e6` listed `?x` from the binder and from the label, and this commit lists neither. On `4e953e6`'s handler the new check fails in exactly those 19 cells.

The committed record of `main`'s lists was rewritten with `origin/main`'s `references.rs`, because the prelude's new class moves every offset and the new cells need a line. The grids pass against it.

**Counts:**

| Grid | Cells | Equalities | Named arguments | Rejected | Listed now | Listed on `main` | Pinned unlisted |
|---|---|---|---|---|---|---|---|
| main | 650 | 481 | 85 | 84 | 102 | 67 | 379 |
| constructs | 32 | 26 | 4 | 2 | 3 | 0 | 23 |
| competition | 93 | 42 | 20 | 31 | 28 | 0 | 14 |

### Checks on `cdb9818`

All run through `nix develop`, tests under `setpriv`, in a worktree with its own target directory, on a clean tree:

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi-oracle-harness --lib hostile` | **pass** (85) |
| `cargo test -p borzoi` | **pass**: 1190 unit, 778 integration (29 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 104 + 47 (30 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

`origin/main` was still `8b90ee6` when I pushed.

Note on round 1's push: I pushed `9202d2c` before noticing that `main` had moved, then rebased and re-checked (`c453240`), and `main` moved again during that run. This round starts from your `e17bf31` on today's `main`, so those intermediate hashes are superseded.

The sections below are the earlier rounds'. Their hashes, check tables and counter names (`label_item_lookups`, `label_files_examined`) are those rounds'.

## Review round 1: what changed

Starting point: `refs/reviews/claude/equality-arguments-of-bare-functions-1474r/1`'s parent, `56ec5c5`, which is my `b6d1d2b` with your credit line (kept). One commit again, amended: **`9202d2c`** (on `origin/main` `55629dd`).

**Checks on `9202d2c`** (worktree, clean tree, its own target directory):

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi-oracle-harness --lib hostile` | **pass** (85) |
| `cargo test -p borzoi` | **pass**: 1189 unit, 778 integration (29 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 104 + 45 |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

The sections after this one describe the first round (`b6d1d2b`). Their commit hashes and check tables are that round's.

### P2: head steps quadratic in a spine's arguments (`references.rs:683`)

`ambiguous_argument_label_ranges` now walks each application spine once, from its outermost application. At each level it collects the possible labels (with the same per-level exclusions as before: an infix application, the `on` wrapper, the argument after a lowered infix operator). It decides the head once, and only if some level has a possible label. Every application node is stepped through once. An infix spine still ends with no head, so is never proved.

### P2: `item_def` per bare application, quadratic in files (`references.rs:703`)

`ProjectLabels`, one per request:
- **Same-file items:** a head declared in the same file is read through `ResolvedFile::resolved_def`.
- **Cross-file items:** a head declared in another file is looked up once per request (a memo by `ItemId`). Its owner is found by binary search over each file's first exported item.
  - The index is built the first time a cross-file head has a label. It costs one pass over the files.
  - It uses only public API (`exports().iter().next().id()`, and `ItemId: Ord`). `ItemId`'s number is private to sema, and its docs say "never by indexing", so I did not read `item_base` numerically.
  - A signature-derived export, whose def `resolved_def` cannot reach, falls back to `item_def`, counted as examining `file + 1` files.
- **Label ranges:** each file's ranges are computed once per request. Before, the cursor's file was computed twice.

`collect_locations` takes the `ProjectLabels`, which holds the fold.

The request's `find_references` span now records the cost: `label_head_steps`, `label_item_lookups` and `label_files_examined`. They are carried back on `ReferencesAnswer` and recorded beside `files_scanned`.

### P3: the record race (`references_equality_argument_grid.rs:358`)

The record is one file per grid, in `tests/manifests/references_equality_argument_grid_main/{Cell,Ctor,Nb}.txt`. Its content is the old file's lines, split by grid. I checked that the three files, concatenated and sorted, equal the old file sorted. Each grid reads and writes only its own file.

### Costs, counted

Two new lib tests in `references.rs`, which read the span's counters:
- `a_curried_call_costs_one_step_per_application`: one call `f (x = x) (x = x) …` or `f true true …` of n = 8 and 64 arguments. It asserts exactly one step per application, which is 2n labelled (each `(x = x)` is itself `(=) x` applied to `x`) and n unlabelled, and no lookup.
- `cross_file_heads_are_looked_up_once_each_and_only_with_a_label`: n = 4 and 32 files, each `open`ing the previous one and calling its `g (x = true)`, or `g true`.
  - It asserts one step per application, and one lookup per labelled call and none unlabelled.
  - It asserts `files examined ≤ n + lookups × (⌊log₂ n⌋ + 2)` labelled, and 0 unlabelled.

| Family | Size | 56ec5c5's algorithm: steps, lookups, files examined | This commit |
|---|---|---|---|
| curried, labelled | n = 8 | 104, 16, 16 | 16, 0, 0 |
| curried, labelled | n = 64 | **4416**, 128, 128 | 128, 0, 0 |
| curried, unlabelled | n = 8 | 72, 16, 16 | 8, 0, 0 |
| curried, unlabelled | n = 64 | **4160**, 128, 128 | 64, 0, 0 |
| files, labelled | n = 4 | 9, 3, 6 | 6, 3, 11 |
| files, labelled | n = 32 | 93, 31, **496** | 62, 31, 188 |
| files, unlabelled | n = 4 | 3, 3, 6 | 3, 0, 0 |
| files, unlabelled | n = 32 | 31, 31, **496** | 31, 0, 0 |

How the left column was measured:
- **Counters on the old algorithm.** I put 56ec5c5's algorithm back into this commit's structure, with the same counters, as a scratch patch (`old-algo.py` in the report branch):
  - `keep` asked at every application, each walking down to the head (counting each step);
  - `item_def` for every `Item` head, counting the returned file + 1 as files examined;
  - no per-request memo of a file's ranges.
- **The tests fail on it:** `a_curried_call…` with `(104, 16, 16)` for `(16, 0, 0)`, and `cross_file_heads…` with 9 steps for 6.
- **The table** comes from a scratch test that prints the costs for both versions without asserting.

The new files-examined column grows as n log n: n to index, then a binary search per lookup.

### Answers unchanged

I recorded every cell's lists, from the binder and from the label, with `BORZOI_RECORD_MAIN_REFERENCES=1` into scratch copies: once with 56ec5c5's `references.rs`, and once with this commit's, under this commit's grid. **`diff -r` finds them identical**, all 722 cells. The committed record (main's lists) was then restored. The grids also pass as committed.

## The claim

In a file its project serves, find-references lists the left of `x = v` when the application's head is a single bare name that the resolver recorded as a function or value, and not a union case. Everything else stays as on `main`.

## What it changes

All of it is in `crates/lsp/src/handlers/references.rs`:
- `ambiguous_argument_label_ranges` (main's filter) takes a `keep` predicate. It skips an application `keep` accepts, after main's own `on`-wrapper exemption.
- The project path, both at the cursor and in every file it scans, calls it with `ProjectLabels::proves`, through `project_ambiguous_label_ranges`.
- The single-file path passes `|_| false`, so it is unchanged.
- `ProjectLabels::proves` walks the application's function past every argument (`App(App(f, a), (x = v))` → `f`), and returns false at an infix application. It accepts only:
  - an `Ident`, or a one-identifier `LongIdent`, never a parenthesised, annotated or dotted head;
  - whose resolver record in the fold (`ResolvedFile::resolution_at` at the identifier's FCS range) is a `Local`, or an `Item` through `ResolvedProject::item_def`;
  - whose `DefKind` is `Value { .. }`, `Parameter` or `PatternLocal`.

  A union case, type, member, entity or deferral is never accepted.
- **No changes** in `crates/sema/src`, the single-file path or the inference manifest.

## Tests

`crates/lsp/tests/all/references_equality_argument_grid.rs` (new; mod line, and a `not-applicable` row in `boundaries.tsv`). Three grids, each one generated project and one FCS call. FCS must check the grid's added files cleanly (round 4's finding), and an error in no file fails the grid.

| Grid | Cells | FCS: equalities / labels / rejected | Listed left sides (main → now) | Pinned unlisted |
|---|---|---|---|---|
| `equality_arguments_are_listed_as_fcs_reads_them`: 1474b's 630 calls (heads × shapes × trivia) | 630 | 481 / 69 / 80 | 67 → **102** | 379 |
| `enclosing_constructs_are_graded_by_fcs` (new) | 30 | 26 / 4 / 0 | 0 → **3** | 23 |
| `competing_bare_heads_are_graded_by_fcs` (new) | 62 | 42 / 20 / 0 | 0 → **28** | 14 |

For each cell FCS accepts:
- **Sound:** every location listed from the binder is a use FCS reports. Every location listed from the label is a use of FCS's symbol at the label.
- **Complete, pinned:** what FCS reports and we don't list is exactly the cell's pinned left side, and the value side where pinned. A cell listing or losing one more fails.
- **Nothing lost:** every location main listed, from the binder and from the label, is still listed. The record is `crates/lsp/tests/manifests/references_equality_argument_grid_main.txt`, 722 lines, one per cell.
  - It was written by the same test with `BORZOI_RECORD_MAIN_REFERENCES=1`, on `58ede1d`'s handler (this commit's `references.rs` checked out from `58ede1d`).
  - The test fails if a cell is in only one of the grid and the record.
- **Known disagreements:** a cell pinned as disagreeing with FCS must disagree. Only the four indexer cells are pinned so.

**Constructs, each with a bare and a dotted head where the construct has one:**
- a plain call, `f (x = v)` and `f(x = v)`;
- `query { for x in H do join y in H on (x = y); … }`;
- `groupJoin y in H on (x = y) into gs`;
- a builder's join-like custom operation with its own condition word: `zipOn y in H by (x = y)`, with `IsLikeJoin = true` and `JoinConditionWord = "by"`;
- a custom operation with a projection parameter named `x`, over a bare and a dotted source: `keep (x = true)`;
- custom operations whose method takes `x: bool` with no projection (`pick (x = v)`, `pick2 (x = v)`);
  - `keep2` and `pick2` are also local functions of `run`, so their names compete with the operations;
- a call in a list comprehension, and in `seq`, `async`, `query` and the cell's own builder;
- `ix.[x = v]` and `ix[x = v]`.

**What FCS says about the constructs:**
- Every `x = v` under a custom operation, a join's condition or a computation expression is an **equality**. That includes `pick (x = v)`, whose method has a parameter `x`. I found no construct where a builder reads `(x = v)` as an argument list with a label. Only the indexers are labels to FCS.
- Inside a builder's computation expression the resolver records neither side of a call's `x = v`. That holds on main and here, so neither is listed, pinned per cell.

**Competing bare heads.** Each cell is two files in one namespace:
- an earlier file with `type S = static member B(x: bool)`, `module Lib = let B (x: bool)`, and optionally an `[<AutoOpen>]` module with `let B`;
- the cell's file, with every ordering of every subset of {`let B (x: bool) = x`, `open Lib`, `open type S`};
- calls `B (x = v)` and `B(x = v)`.

FCS reads 20 as `S.B`'s label and 42 as equalities. The resolver records `B` as a function in 28 cells, and FCS agrees with every one.

It leaves `B` unrecorded, so the left side unlisted as on main, in the 14 cells pinned in `UNPROVED_COMPETITIONS`:
- an `open Lib` after an `open type S`, whichever comes first among the file's own `let B`;
- the auto-opened `B` alone.

**An existing pin moves.** `handlers_references_diff`'s fixture has `let check b = b` and `let a = check (viaFilter = 1)`. On main, `viaFilter` was pinned in `FALSE_EMPTY` (`[]` without the declaration where FCS reports a use) and in `EXPECTED_DECLINED`, from its definition and from its use. Now it is listed, as FCS reports, and the pins drop it. `viaCallee` in `not (viaCallee = 2)` stays: the resolver does not record `viaCallee`, because it doesn't prove `not` a function.

## Mutations

All run on the grid (`cargo test -p borzoi --test all references_equality_argument_grid::`):

| Mutation | Result |
|---|---|
| No application kept (main's filter) | **Fails** in all three grids (35 + 3 + 28 completeness pins) |
| Any `DefKind` accepted (kind check dropped) | **Fails**: the 630 grid lists `Case (x = v)`'s left side (9 cells, "`declines` is out of date") |
| Any recorded resolution accepted, or none (`_ => return true`) | **Fails on soundness**: `[ t ] \|> List.map _.I(x = v)` lists the label as the local `x` from the binder and from the label. FCS reads it as `I`'s parameter. On main only this filter hides it. |

**A guard I tried and dropped.** At first the commit also refused any application inside a computation expression, to cover a custom operation that might take `(x = v)` as a method's argument list. With the guard removed, every grid still passed. FCS reads all those cells as equalities, and the resolver records nothing inside builders' computation expressions. I removed it and added the computation-expression cells above instead, so FCS grades that ground rather than a rule.

## Checks (all through `nix develop`, tests under `setpriv`)

On `b6d1d2b`, rebased onto `55629dd` (worktree, clean tree):

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi-oracle-harness --lib hostile` (the boundaries table) | **pass** (85) |
| `cargo test -p borzoi` | **pass**: 1187 unit, 778 integration (29 ignored), 1 + 3 other |

The rebase from `58ede1d` onto `55629dd` conflicted only in `boundaries.tsv`, beside #2159's new row (`reference_set_msbuild_diff.rs`). I kept both rows. Between those commits, `main` changed no file under `crates/sema/src` and, in `crates/lsp/src`, only project-reference code (`project_deferral`, `project_graph`, `semantic.rs`, `workspace.rs`). `references.rs` is untouched, so the record of main's lists still describes `main`. The grid's "nothing lost" check passed against it after the rebase.

On the first version, `43d4648` on `58ede1d`:
- `cargo test -p borzoi-corpus-diff` **passed** (104 + 45).
- `bash tools/ci/corpus-sweeps.sh lsp` **passed** (5 steps).
- Clippy **failed**: a complex tuple type, and `fs::read_to_string` in the grid, which `crates/lsp/clippy.toml` bans. The grid now reads through `common::host_fs`.
- Doc **failed**: the module docs linked to the private `ProjectLabels::proves`.
- `cargo test -p borzoi` **failed** one test, `handlers_references_diff` (`viaFilter`, above).

All three were fixed in the amend. The corpus-diff tests and the lsp sweeps were not rerun after the amend and the rebase. The amend touched only tests and a doc comment, and the rebase brought in project-reference code.

## To file (FCS and `main`'s answers)

Each was run as one project through `fcs-dump`, with `main`'s (`58ede1d`'s) handlers. This commit changes none of these answers. Offsets are bytes.

### 1. Indexers: `ix.[x = v]` and `ix[x = v]`

```fsharp
module P1
type Ix() =
    member _.Item with get (x: bool) = x
let run (x: bool) =
    let ix = Ix()
    ix.[x = x]
```

(P2 is the same with `ix[x = x]`.)

| | Answer |
|---|---|
| FCS | No errors. At the label (`x`, 109..110), a use whose declaration is 50..51: `Item`'s parameter `x`. |
| hover at the label | "`x` — parameter" (`run`'s) |
| definition | 72..73, `run`'s `x` |
| references from the label, with declaration | `[72..73, 109..110, 113..114]`: `run`'s binder, the label and the value |

Main is the same for `ix[x = x]` (label 108..109). From `run`'s binder, main lists the label too. The grid pins all four cells (`ix`/`M.ix` × `.[ ]`/`[ ]`).

### 2. The dot-lambda's label: `_.M(x = x)`

```fsharp
module P3
let startIndex = 1
let r = [ "hello" ] |> List.map _.Substring(startIndex = startIndex)
```

| | Answer |
|---|---|
| FCS | No errors. At the label (73..83), a use whose declaration site FCS gives as 61..97, the whole `_.Substring(startIndex = startIndex)`. That is not the module value at 14..24. |
| hover at the label | "`startIndex : int` — value" |
| definition | 14..24, the module value |
| references from the label, with declaration | `[]` (the filter) |

The resolver records the label as the module value, and only the references filter keeps it out of a list. The "any resolution accepted" mutation shows it.

### 3. `Circle(radius = 2.0)`

```fsharp
module P4
type Shape = Circle of r: float
let radius = 1.0
let c = Circle(radius = 2.0)
```

| | Answer |
|---|---|
| FCS | Error FS3174, "The union case 'Circle' does not have a field named 'radius'." No use at the label (74..80). |
| hover at the label | "`radius : float` — value" |
| definition | 46..52, the module value |
| references from the label, with declaration | `[]` (the filter) |

## What I did not check

- The whole-project gate (`tools/ci/project-corpus-gate.sh`) was not run.
- `corpus-sweeps.sh sema` was not run: nothing in sema changed.
- I have not measured how often a bare function or value head occurs on the corpus.

## Doubts, for the reviewer

- `main_lists` records main's answers for the grid's own cells, so "nothing lost" is proved over those 722 cells, not in general. The general argument: the change only removes ranges from a set that is subtracted from the list, in the project path only, so no list can lose a location. The scan and the cursor check use the same set.
- The record's semantics are tied to the commit it was taken on. Rewriting it from a later handler with `BORZOI_RECORD_MAIN_REFERENCES=1` would record that handler's lists, not main's. The constant's doc says so.
- `seq { yield g (x = v) }` (and `async`, `query`, a builder) lists neither side, because the resolver records nothing in those bodies. That is the resolver's gap, as on main. The grid pins it, so it fails when the resolver starts recording there.
