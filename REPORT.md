# Report: borzoi #6, `let!`/`use!` with an explicit `in` outside a block

- Branch: `claude/bang-binders-with-in-6`
- Commit: `8d510a4`, one commit on `origin/main` `f34fcc4`. It replaces `a659baf` (first round) and the coordinator's `8898226a6` (round-2 base, from `refs/reviews/claude/bang-binders-with-in-6/2`).
- Source: `582572935` on `origin/claude/night/fix-cst-operands`.
- Trailer: `Co-Authored-By: Claude Opus 5.6`, kept from the coordinator's `8898226a6`. No `Claude-Session` line.
- Status: **only losses with no-binder twins on `main` remain. I have stopped here, as asked.** Counts: 2332 cells are worse than `main`. All 2332 are accepted as `main`'s own gaps: 2244 under #2094 and 88 under #2095. None fall under #2096, and none are unexplained.

## Round 1, summarised (details in the commit message)

- Port: `git cherry-pick 582572935`. `parser_diff_compexpr.rs` conflicted: I dropped #1394's `do`/`do!` tests and kept #6's. `docs/fcs-divergences.md` also conflicted: I kept `main`'s "Invalid prefix-operator shapes" entry and took #6's two entries.
- Defect 1 (wrong accept, `let v =⏎    (let! x = m⏎        x)`) and defect 2 (wrong reject, `let v = (let! x = m in⏎        and! y = n in x)`) were confirmed against FCS as failing differential cases before the fix. They are now in `diff_non_block_bang_binders_rejected` and `diff_ast_non_block_bang_binders_with_in`.
- Grid `parser_diff_bang_binder_grid::diff_bang_binder_grid` holds every cell to FCS's verdict and tree. The coordinator widened it with `Column::Body` and `Left = head-1` and two frames: 4,074 cells, 0 divergences, `KNOWN` empty.

## Round 2: the two recovery regressions

I confirmed both on `8898226a6`: each lost `let after = 2` and `let last = 0`, which FCS keeps.

1. `(let! x = m)⏎let after = 2⏎let last = 0`. When a swallowed `)`/`}` is next, the group now ends with no body. It reports "expected computation-expression body after binder" (zero width, at the closer) and consumes nothing of the enclosing construct.
2. `a + let! x = a in and! y = n in⏎let after = 2⏎let last = 0`. A separator after a raw `and! … in` now ends the group. The parser reports "unexpected line break after the `in` of an `and!` binding outside a block" and leaves the separator to the enclosing sequence.

The recovery grid then exposed more losses of the same kind. It took three more rules, all in `parse_let_or_use_bang` (`crates/cst/src/parser/expr_atom.rs`):

3. A raw binding without its `in` has no declaration context of its own. It closes only the `BlockBegin`s it opened itself (`close_raw_binding_without_in`, which counts them over the filtered tokens since the binding started). It does not use `close_binder_binding`, which would also eat the enclosing `let`'s `BlockEnd`/`DeclEnd`.
4. A separator after an unterminated binding ends the group, as in fix 2.
5. When an `and!` follows a binding, across at most one `DeclEnd` and then one `BlockSep` (`and_bang_ahead`), the group always takes it, even after a failed binding. Otherwise the stray `and! … in` reaches the enclosing `let` and turns it into `let … in`. This is also why rules 2 and 4 say "unless another `and!` follows".

### Did the fixes keep needing special cases?

Partly. The losses went 640 → 740 → 758 → 202 → 138 → 0 on the `let`-tail grid as I added rules 1 to 5. Each rule is general, not keyed to one cell, but each new rule exposed the next. They all share one shape: an operand-position construct consumes a `BlockSep`/`BlockEnd`/`DeclEnd` that the lex filter emitted for an *enclosing* context. The parser cannot see which context owns a virtual token.

**One place that could enforce it (a hypothesis; I have not tried it):** the lex filter knows each virtual's owning context when it emits it. It could tag every closing or separator virtual with the depth of that context. Body gathers (`parse_bare_seq_body`, `close_binder_binding`, and the sequence loops) could then refuse a virtual whose depth is shallower than their own. That would replace rules 1 and 3 to 5, and the matching rules for `do`/`lazy`/plain `let`, with one check in the token cursor. #2094 to #2096 look like the same class on `main`.

## Recovery grid (`recover_bang_binder_grid_keeps_declarations`, an ordinary test, not ignored)

- Sources: every verdict-grid cell, and every cut of its binder group after each token, with and without its closing paren, in both frames (`let r =` body, module-level expression). Each is followed by each of three tails: `let after = 2⏎let last = 0`, then `;⏎` before that, then `do ()⏎` before that. Deduplicated, that is **62,280 sources**.
- Grading: where FCS accepts the source, our verdict and tree must equal FCS's (`assert_verdicts_match_on`). In 0 cells do they differ. Where FCS rejects, every unit FCS recovers (`common::recovery::fcs_units`, headers excluded, so the first declaration is graded too) must be in ours with an equal key (scope, start, kind). Every miss is pinned in `tests/manifests/bang_binder_recovery.txt` (13,684 lines). `main`'s parser misses 18,560 (`bang_binder_recovery.base.txt`, written by `tools/cst-grid-base.sh` over `f34fcc4`; the script now includes this test).
- Worse than `main`: a key in our manifest that is not in the base. 2332 such keys. Each is accepted only if a twin of the same cell without a binder loses the same declaration on this branch. The twins are the group spelled with plain `let`, a bare name `x`, or a bare `lazy`, each with the same prefix, closer and tail. Each accepted key is counted under the issue its tail exhibits: `do ()` gives #2094, `;` gives #2095. The test prints `62280 cells; 13684 lost declarations; 2332 worse than `main`, accepted as gaps `main` has: {"#2094": 2244, "#2095": 88}`. **Unaccepted: 0.**
- I spot-checked the twins on `main` by hand. `a + let x = m in⏎;⏎let after…` loses both decls on `main` (#2095). `(let x = m in x⏎do ()…` and `(f x⏎do ()…` lose `let r`/`after`/`last` on `main` (#2094). `a + x⏎;⏎…` and `a + b c⏎;⏎…` lose nothing, so a bare-name twin is not an automatic excuse.
- Timing: the whole group (both grids) takes about 137s inside the full suite. The verdict grid alone takes about 16s. Because that is within the ordinary suite, there is no ignored sweep and no `corpus-sweeps.sh` change.
- The clean-input assertion (FCS-accepted sources must match) runs last in the test, so that `tools/cst-grid-base.sh` can write `main`'s base, which does diverge there.
- `docs/parser-recovery-oracle.md` has a paragraph on the test and its rules. The `boundaries.tsv` row covers both grids as not-applicable (closed tables).

## Commands and results (round 2; `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

- Final gate on the committed tree (amended after it with one doc paragraph and the commit message only):
  - `cargo fmt --check`: ok.
  - `cargo test -p borzoi-cst`: lib 1343 passed; `all` 4147 passed, 69 ignored, 0 failed (1411s).
  - `cargo test -p borzoi-sema`: lib 370 passed; `all` 1923 passed, 40 ignored, 0 failed (1692s).
  - `cargo test -p borzoi-oracle-harness hostile::`: ok.
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok.
  - `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok.
  - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`, and the same featureless: ok.
  - `bash tools/ci/corpus-sweeps.sh cst sema` (outside `nix develop`, under `setpriv`): exit 0 (2849s), with no manifest movement. Parser corpus: "6769 files | 5964 match | 33 range-divergent | 0 ast-divergent | 22 we-accept/fcs-reject | 720 both-reject | 17 we-reject/fcs-accept", the same as round 1.
- Failures along the way:
  - `tools/cst-grid-base.sh` failed on `main` at first: the clean-input assertion fired before the base was written. I moved that assertion to the end.
  - The module frame panicked on `expect("a line break")`: a module-level cell has no newline before its head. Fixed with `map_or(0, …)`.
  - `cst-grid-base.sh` also rewrites the other grids' base files. I restored those each time, because they are out of scope.
  - Several intermediate recovery runs failed with worse-than-`main` counts, as listed above.

## Mutations (round 2, each caught by `recover_bang_binder_grid_keeps_declarations` as manifest movement; each restored afterwards, tree clean)

- M1: the closed-paren stop ignored (fix 1). The manifest gains 2268 lines, e.g. `(let! x = m in and! y = n in and! z = o in)⏎;⏎let after…` loses `let after = 2`.
- M2: a raw `and! … in` before a separator continues the group (fix 2). The manifest gains 600 lines.
- M3: a raw binding without `in` closes through `close_binder_binding` (rule 3). The manifest loses 88 lines and gains 2092.
- M4: `and_bang_ahead` always false (rule 5). The manifest loses 242 lines and gains 576.
- Round 1's mutations A to C (defect checks and dispatch) are unchanged and were caught as reported before.

## Not checked

- `cargo test -p borzoi` (lsp), the workspace-wide `cargo test`, `tools/ci/project-corpus-gate.sh`, and the lsp sweeps.
- Diagnostic messages and spans against FCS: the grids grade verdicts, trees and recovered units, not diagnostics.
- A codex review: the brief forbids me running one.
- Operand positions beyond the three contexts (tuple element, `match` scrutinee, `while` condition, …).
- `do`/`do!` (#1394): left alone, as asked.

## For the reviewer

- The twin acceptance is a test-side rule (`accepted_as_twins`). A key is accepted when a twin loses a declaration with the same line text (plain-`let`-normalised), or one at the same offset within the shared prefix. It does not require the twin's loss to appear on `main` as well, only on this branch. I verified a sample on `main` by hand, as above. If that should be enforced mechanically, the twins would need to run through `cst-grid-base.sh` too.
- I pushed a WIP branch, `claude/bang-binders-with-in-6-recovery-wip` (`db0959a`), mid-round. It is superseded by `8d510a4`, and you can delete it.
