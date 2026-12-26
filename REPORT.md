# 1474b: equality arguments are uses, narrowed (round 4)

Branch `claude/equality-arguments-are-uses-1474b`, one commit on `origin/main` (`a6b183f`): **`c6e2a06`**.

**Status: verified.** The full check set passed on `c6e2a06` itself. `origin/main` has not moved since `a6b183f`.

## What changed since round 3 (`bf88e83`)

Your copy `bf88e83` is the starting point. Its grid changes are kept: declines pinned cell by cell, and a refusal of a project that FCS didn't check cleanly. On top of it:

1. **Only a bare name proves a function** (`crates/sema/src/resolve/exprs.rs`, `callee_kind`).
   - A dotted head (`A.B (x = v)`, `List.contains (x = v)`, `First.g (x = v)`) is `MaybeNamed`, so its label is unrecorded.
   - This is done where the resolver decides, so hover and go-to-definition get it too. Hover and definition on `B` itself are unchanged; that is the `main` bug you are filing.
2. **No single-file fallback in a served implementation file** (`crates/lsp/src/handlers/references.rs`, `project_references`).
   - From the moment the folds are found to serve the cursor's file, every answer they can't give is the project's decline (mode `project`, target `none`, `[]` at this commit). That covers three cases:
     - a cursor they serve nothing at;
     - a missing inference fold;
     - the file missing from the inference fold.
   - **Signature files are excepted.** A `.fsi` slot has no resolutions in the folds, so the single-file read as a signature still answers there. Without that exception, `references_refusals` lost `Inner`'s list in the signature file (the full run below caught it).
3. **Grid:**
   - `M.g`, a module-qualified function, is a new head in the main grid, and joins `DECLINED`.
   - A new test, `competing_receivers_are_graded_by_fcs`, covers 416 cells. Each is two files in a namespace of its own, all in one project with one FCS run.
     - **Earlier file:** any subset of: a value auto-opened; a value in an opened module `Lib`; a namespace module `A`; a module `A` in an opened module `Mods`.
     - **Cell's own file:** every ordering of every subset of: the `open`s; a nested module `A`; `let A = T()`.
     - **Calls:** `A.B(x = v)` and `A.B (x = v)`.
     - **Cursor:** on the binder and on the label.
   - FCS accepts all 416 (the test asserts zero rejected). It reads 380 as named arguments and 36 as equalities, and our 36 left sides are declined.
4. **Two sema tests narrowed to the new claim:**
   - `resolve_named_args_diff::a_cross_file_function_head_keeps_both_equality_operands`: the `First.g`/`First.h` program now *asserts* the left operand unrecorded, and still that FCS reports it as a use. The `open First` program still requires both operands.
   - `named_argument_labels_never_bind_a_local`: `List.contains (a = a)` no longer requires its left `a` committed. The soundness loop still grades any commitment there.
   - **This changes what those tests require.** It is the narrowing you asked for, and each has a comment saying why.

## The two review findings

- **P2 `references.rs:400`** (auto-opened value vs. nested module). On the round-3 tree the competition grid fails with 72 disagreements, including exactly this cell (`[AutoOpenedValue] [Module]`). There FCS gives the label to `T.B`'s parameter and we listed it as the local. It now passes.
- **P2 `references.rs:262`** (label cursor through the single-file fallback, `A` from `open`). After change 1 the single-file analysis cannot prove a dotted callee either, so this case is already gone without change 2.
  - **With change 1 in place, I could not construct a case where the fallback gives a different list.** The single-file env reads no references and defers a name that an `open` after its declaration could rebind (#1600). So at a label it is no less cautious than the project.
  - Change 2 is therefore defensive. It is pinned through telemetry by `a_cursor_the_project_declines_is_not_answered_alone`: at a method's label in a project file, `mode` is `project`, and no `find_references.single_file` span exists. With the fallback restored at the unserved cursor, the test **fails** (`single_file` ≠ `project`).
  - I did not search for other positions where the fallback differs beyond the existing tables. 1474c's `references_served_target_exhaustive` counts "cursors where the single-file fallback still lists" and asserts zero, in its fixtures.

## Mutations

| Mutation | Result |
|---|---|
| Dotted heads proved as before (`callee_kind` covering the whole path) | Competition test **fails** (72 disagreements). Main grid **fails**: `M.g`'s left listed, so `declines` is out of date. |
| Single-file fallback restored at an unserved cursor | `a_cursor_the_project_declines_is_not_answered_alone` **fails**. Both grids still pass, as explained above. |
| (Round 1) `is_equals_operator` → trimmed text | Grid and `resolve_named_args_diff` **fail**. |
| (Round 1) dot-lambda argument → `resolve_expr` | Grid and `resolve_named_args_diff` **fail**. |

## Checks

All run through `nix develop`, tests under `setpriv`.

**Before the fixes for clippy, `Inner` and the sema tests** (worktree on `bf88e83`, uncommitted; the container restarted mid-run):

| Command | Result |
|---|---|
| fmt | **pass** |
| workspace clippy | **FAILED**: `Tally::rejected` unused (now asserted zero in the competition test) |
| featureless sema clippy | **pass** |
| doc (borzoi, sema; and featureless sema) | **pass** |
| `cargo test -p borzoi` | 1162 unit pass. Integration: 773 passed, **1 failed**: `references_refusals`, where `Inner` in Sig.fsi lost its list. Fixed by the signature exception above. |
| `cargo test -p borzoi-sema` | 370 unit pass. Integration: 1922 passed, **2 failed**: the two `resolve_named_args_diff` tests above, now narrowed. |
| corpus-diff tests, `corpus-sweeps.sh lsp sema` | **not reached** |

**After the fixes, before the rebase onto `a6b183f`:**

| Command | Result |
|---|---|
| `cargo test -p borzoi-sema --test all resolve_named_args_diff::` | **pass** (5) |
| `cargo test -p borzoi -- references` | **pass** (12 lib, 43 integration) |
| `cargo test -p borzoi --test all references_equality_argument_grid::` | **pass**. Counts: 630 cells (481 equalities, 69 named, 80 rejected, 42 declined); competition 416 cells (36 equalities, 380 named, 0 rejected, 36 declined). |
| `cargo test -p borzoi --lib handlers::references` | **pass** |

**On `c6e2a06` itself (main checkout, clean tree):**

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` (featureless) | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-sema` | **pass** |
| featureless sema doc | **pass** |
| `cargo test -p borzoi` | **pass**: 1180 unit, 775 integration, 1 + 3 doc/other |
| `cargo test -p borzoi-sema` | **pass**: 370 unit, 1924 integration |
| `cargo test -p borzoi-corpus-diff` | **pass**: 104 + 45 |
| `bash tools/ci/corpus-sweeps.sh lsp sema` | **pass**, all 13 steps. `path-equal-buffers` first failed with `ENOSPC` (the container's disk filled in `package_swap_tests.rs:298`). I freed space and reran that step on its own, and it passed (`package_swap` deep test, then the path-equal deep test). |

**Manifest movement from the dotted-callee narrowing: none.**
- `infer-corpus-dump` and `resolve-corpus` both passed against the manifests committed in this branch, with no regeneration. Those manifests include round 1's two-line regeneration for the equality fix.
- So the resolution and inference manifests lose **0** lines to the narrowing, which is "nothing but such labels" trivially.
- I have **not** counted how many qualified-callee equality labels the corpus holds. Those manifests evidently don't grade any. A zero diff tells you the narrowing took nothing they pin. It does not tell you it took nothing.

## Answer to your question about `main`

Yes. Hover on `B` gives the module's function, and go-to-definition jumps to it, while FCS calls `T.B`.

## Doubts, for the reviewer

- The narrowing costs every equality argument under a qualified module function (`List.contains (x = v)`, `M.g (x = v)`): their left sides are now unanswered from the binder. The corpus manifests did not move (see Checks), so no graded item lost an answer. The number of such sites in the corpus is uncounted.
- The `First.g` test's name, "keeps both equality operands", is now true only of its `open First` half. I left the name unchanged.

## Not checked

- The whole-project gate (`tools/ci/project-corpus-gate.sh`) was not run. Only the `borzoi-corpus-diff` test suite was.
- I have not tried rebasing onto #2163, which overlaps with `is_equals_operator`. Once it merges, I'll rebase onto it and drop the duplicate, together with the tests that only cover it.
