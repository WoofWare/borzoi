# #1394: `do` and `do!` as an operand — port report

## Round 2: BLOCKED, stopped as instructed

Branch `claude/do-as-an-operand-1394` is one commit,
`f0b9a3450b0675321b16497725ff3577406a4803`, on `origin/main` `c20054f`:
the coordinator's `69216580b` (identical to my round-1 diff), rebased
without conflict, plus the reworked recovery test and its regenerated
manifests. **No parser change was made in this round**, and on that commit
`diff_do_operand_recovery` **fails**, as it should: it finds 2,020
declarations FCS and `main` keep that the branch loses.

### The test (review points 1–3): done

1. Header units (no enclosing scope; `start` is the module's ordinal) are
   left out, so the first declaration is graded. Both recovery manifests,
   base included, regenerated (`main`'s base at `c20054f`: 39,182 keys).
2. Clean input is a hard assertion: where FCS accepts a source we must
   accept it with FCS's normalised tree. It runs after the base is written,
   so `tools/cst-grid-base.sh` still works over `main`. **On the branch it
   passes: every FCS-clean source of the product is ours with FCS's tree**
   (run with the base check disabled, then restored), including the review's
   `let v = a + do f + 1 done…`.
3. Heads: `let v = `, `let v =⏎    `, bare (the expression is the
   declaration). Tails: `let after`/`let last`; a stray `;` then both; `do ()`
   then `let after`. 3 × 3 × the cut set, deduplicated by text (a cut ending
   in `;` before the plain tail is the stray-`;` source of the cut before
   it): about 225,000 sources, ~3.5 min as an ordinary test on this 4-core
   machine (no ignored sweep: CI lists sweep steps by name in `ci.yml`,
   which this port may not edit). Too slow for an ordinary test? Then it
   needs sampling or a CI step; I did not sample.

Fixed on the way: the first version produced duplicate sources (two
expression/tail pairs spell one file), which made `Manifest::from_entries`
panic; sources are deduplicated by text.

### It finds both review regressions (confirmed against FCS by the test's own FCS units)

- `a + do⏎;⏎let after = 2⏎let last = 0` (and `a + do!`, `a && do`): FCS
  keeps `after` and `last` as module-level `Let`s, `main` too; the branch
  nests them in the `do`'s body.
- `let v = (do! f⏎do ()⏎let after = 2`: FCS keeps `v` as a `Let`; `main`
  keeps it; the branch loses it (the file becomes one `EXPR_DECL`).

### All 2,020 regressions, by family

| family | count | example |
|---|---|---|
| A: unclosed bracket holding a `do!`/`do` operand, then the `do ()` tail: first declaration lost | 1,709 (1,589 `do!`, 120 `do`) | `let v = (do! f && b⏎do ()⏎let after = 2` |
| B: stray `;` tail after an operand `do`/`do!` (empty body, broken follower, or a closed paren with an offside follower): the `let`s after lost | 259 | `a && do⏎;⏎…`, `(do! f⏎ ,)⏎;⏎…`, `let v = a && do f⏎&&⏎;⏎…` |
| C: closed paren with an offside follower, plain or `do ()` tail: the `let`s after lost | 52 | `(do! f⏎ ,)⏎let after = 2⏎let last = 0` |

### Why I stopped: no single rule, three pre-existing generic gaps

Each family has a keyword-free twin where `main`'s parser (the branch's
parser on those sources is `main`'s: the change touches only `do`/`do!`
paths) loses exactly what FCS keeps. Probed against FCS:

| gap | keyword-free source, FCS keeps / we keep | port family |
|---|---|---|
| G1: a `let` whose RHS leaves a bracket unclosed, then a column-0 `do` declaration: the `let` becomes a `let … in` expression | `let v = (a⏎do ()⏎let after = 2`: FCS `[Let, -, Let]`, us `[Expr, -, nowhere]`; same for `(a && b`, `(lazy f`, `[a`, and `(do f`, which `main` already admits | A |
| G2: a stray `;` line after a broken expression: the declarations after it are lost | `a && lazy⏎;⏎let after = 2⏎let last = 0`, `let v = a && b⏎&&⏎;⏎…`, `a && (f⏎ ,)⏎;⏎…`: FCS keeps both `let`s, we keep neither | B |
| G3: a closed paren whose body has an offside follower | `(lazy f⏎ ,)⏎let after = 2⏎let last = 0`: FCS keeps both, we keep neither | C |

(For contrast, the bare `do⏎;⏎let after = 2⏎let last = 0` is not a gap:
FCS nests the `let`s too.)

The port does not add a recovery mechanism; admitting `do`/`do!` as an
operand and after `(` routes them into these three. The coordinator's
guess (operand-body recovery consuming the module's tokens) is right for
G2's empty-body cells (`a && do⏎;`, where the lex-filter opens the body
block at the column-0 `;`, so the later `let`s arrive inside it), but G1 is
the module-level `let` deciding it is `let … in` after a damaged RHS, and
G3 is the paren's recovery, not a body's. One rule would have to fix three
generic recovery paths in `decls`, paren recovery and the `;`-separator
handling, each of which `main` already gets wrong for `lazy`, plain
parentheses and plain infix operators, and each shared by the other
recovery grids (module_recover, rhs_error, bracket_leftovers, debris). A
`do`/`do!`-only guard at each would be the list of special cases the
brief rules out.

### Options as I see them (the coordinator's call)

- Keep only the forms that recover cleanly. From the families, that would
  mean dropping `do!` after `(` (most of A and C) and keeping the infix
  operand; but the infix operand alone still hits G2 (`a && do⏎;`, ~24
  cells per keyword) and part of A (`a && do f⏎ .[ done⏎do ()`). So no
  subset of this change is regression-free on this grid; dropping both gates
  is the night commit's whole claim.
- Or fix G1–G3 generically first (each a separate issue, each improving
  `main` on its keyword-free twins), then land this port on top unchanged.
  I recommend this: the twins above are ready-made failing cases.

### Commands this round

- `git fetch origin +refs/reviews/claude/do-as-an-operand-1394/1:…`; its
  parent `69216580b` diffed against my `d69a678`: identical. Reset the
  branch to it, `git rebase origin/main` (`c20054f`): clean.
- `CARGO_BUILD_JOBS=2 bash tools/cst-grid-base.sh` twice: the first run hit
  the duplicate-source panic, so no `do_operand_recovery` base; after the
  dedupe, ok. Only `do_operand_recovery.base.txt` kept, the other base
  files it rewrote reverted.
- `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all -- parser_diff_do_operand_grid::diff_do_operand_recovery`:
  FAILED (expected): "2020 cells of `do_operand_recovery` diverge from FCS
  where `main`'s parser agrees with it" (manifest regenerated, 32,255 lines).
- The same with the base check disabled: ok (clean gate passes).
- A throwaway `#[ignore]` probe test (removed) for the keyword-free twins.
- `cargo fmt --all --check`, `cargo clippy -p borzoi-cst --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`: ok.
- The container restarted mid-round; one test run was lost and re-run.

### Not run this round

The whole `borzoi-cst` suite, `cargo test -p borzoi-sema`, the cst and sema
sweeps and workspace clippy: no parser change was made, and the branch is
known to fail `diff_do_operand_recovery`, so they would not tell anyone
anything the round-1 runs did not.

## Round 1 (superseded where round 2 says otherwise)

Branch: `claude/do-as-an-operand-1394`, one commit on `origin/main`:
`d69a6782d318ae42ca0c80a46374bad37791f266` (on `f34fcc4`).

Ported: `70d18e906` from `origin/claude/night/fix-cst-operands`
(`eddae6dff` ignored as superseded), with the two Codex-found defects fixed,
FCS-confirmed differential cases for each, a generated grid against FCS, and
(at the coordinator's request) a recovery check against FCS and `main`.

## Conflicts

None. `git cherry-pick 70d18e906` applied cleanly on `15a59e8` (the
`origin/main` the branch was cut from). At the end `origin/main` had moved
to `f34fcc4` (seven commits, two in cst: `( & )` #1640 and the byte-order
mark #1381); the squashed commit rebased onto it cleanly, and the checks
marked "after the rebase" below were re-run there.

## Does the argument still hold on today's main?

Yes. 176 commits landed between the night branch's base and `15a59e8`; I
read the parser ones by title and the one closest in kind, `67a9a09`
(#951, an expression `let` with no `in`/`ODECLEND` is an error, recovered in
place), in full. The night commit's claim (FCS's `declExpr` takes
`ODO`/`ODO_BANG` as an infix operator's right operand and inside
parentheses; our two gates left them out) is unchanged on main: on main the
grid below has `a + do f` etc. rejected where FCS accepts (2,723
fcs-accepts-we-reject cells on main, 0 on the branch). #951's in-place
recovery does not fit defect 2: there FCS enters an error state (FS0010 at
the token after the body), so a plain error is right, and the grid and the
recovery check agree with FCS on it.

## What changed beyond the night commit

1. **`<-` assigning to a `do`** (`expr_op.rs`'s `<-` gate): `a + do f done <- g`
   (and `do!`) parsed as an assignment whose target is the `do`. FCS rejects
   it (a `do` is a `declExpr`, not a `minusExpr`). `at_decl_expr_construct_head`
   (`expr.rs`) now counts `Virtual::Do`/`Virtual::DoBang`. A `<-` inside the
   body (`a + do f <- g`) is still the body's assignment (FCS agrees: tested).
   I deliberately did not add them to `decl_expr_keyword`, which also drives
   `maybe_warn_keyword_after_prefix`: that would have changed #1372's
   prefix-operator behaviour, which is out of this ticket's claim.
2. **`do!` body closed before an operator** (`expr_atom.rs`): `parse_do_bang`
   and `parse_do_expr` now report the token standing where the `ODECLEND`
   must be (`consume_do_decl_end`) instead of carrying on silently.
   **The ticket's example `let v = (do! f⏎  + 1)` is accepted by FCS** (the
   `+` is left of the `(`, which pops the paren context; FCS parses
   `(do! f) + 1`, and so do we — tested as a clean-tree match). The defect is
   real at other columns: `let v =⏎    (do! f⏎      + 1)` (`+` right of the
   `(`, left of `f`), `g (do! f⏎        , 1)`, `(do f⏎      ; 1)` — FCS
   rejects all three, the unfixed port accepted them, the fix rejects them.

## Confirmation against FCS before the fixes

With the night commit applied and both fixes reverted:
- `parser_diff_compexpr::diff_do_operand_is_no_assignment_target` FAILED
  ("we accept, FCS rejects" for `let x = a + do f done <- g`).
- `parser_diff_compexpr::diff_do_bang_body_closed_before_an_operator` FAILED
  (the three rejected shapes above accepted).
- The grid (then 13,340 cells, before the computation-expression braces were
  added) reported 854 non-prefix cells FCS rejects that we accept
  (`done`/`<-` after a newline, `done` on the same line, and `:`/`;`/`=`/`+`/`,`
  on the next line at certain columns).

With the fixes: 0 such cells.

## The grid (`parser_diff_do_operand_grid::diff_do_operand_grid`)

`do f`/`do! f` × 25 befores (nothing, nine infix operators incl. `<-`, `:=`
and `,`, application, four prefix operators, eight bracketed positions, two
computation-expression braces) × 17 followers (incl. `<-`, `:=`, `:`, `:>`,
`,`, `;`, `done`, `done <- g`) × 9 line/column placements × 2 frames =
14,500 cells, each held to FCS (verdicts; trees where both accept; the
recovery relation where both reject). Asserts no cell FCS rejects is
accepted except after a prefix operator (#1372, pinned), and that FCS both
accepts and rejects. Manifest `tests/manifests/do_operand_grid.txt`:

| | main (13,340-cell version) | unfixed port | branch (14,500) |
|---|---|---|---|
| fcs-accepts-we-reject | 2,723 | 0 | 0 |
| fcs-rejects-we-accept | 1,879 (505 non-prefix) | 2,228 (854 non-prefix) | 1,304 (all prefix, #1372) |
| both-reject divergent | 375 | 220 | 220 |
| both-reject outside-damage | 4,303 | 3,998 | 4,516 |
| both-accept-another-tree | 0 | 0 | 0 |

**Worse than main on 72 cells**, all `a OP do f⏎<ws>; 1⏎let after = 2`:
outside-damage on main → divergent here. Probing showed the same divergence
for `let v = a + b⏎ ; 1⏎…` and `a + lazy f`: a pre-existing recovery gap
(after a stray `;` line FCS keeps `1` as a module-level expression; we drop
it). The port routes `do` operands into it rather than causing it. These
cells are pinned, not fixed (fixing the `;` recovery is a separate change).
The recovery check below does not see them as losses because the lost unit
is the `1` expression, not one of the graded `let`s.

## The recovery check (`parser_diff_do_operand_grid::diff_do_operand_recovery`)

Added after the coordinator's request (sister ticket 6's `let!` regression).
Every grid expression, whole and cut after each token (lexed with the
crate's lexer), with and without the closers the cut lost (the rest of the
bracket around the keyword; ` done` after a `do` whose `done` was cut),
framed as `let v = E⏎let after = 2⏎let last = 0` and
`let v =⏎    E⏎let after = 2⏎let last = 0`: 50,336 distinct sources, all of
them, no sampling (~45–75 s as an ordinary test, so no ignored sweep; an
ignored sweep would also need a `ci.yml` step, which this port may not
add). For each of `let v`/`let after`/`let last` that FCS keeps
(`common::recovery::fcs_units`), ours must be the same kind at the same
depth, or be pinned (`tests/manifests/do_operand_recovery.txt`), and a
declaration lost or of another kind (any difference, where FCS accepts) must
be in `do_operand_recovery.base.txt`, generated from `main`'s parser by
`tools/cst-grid-base.sh` (which now lists this test).

Result: 7,912 declarations FCS keeps and we lose (7,793 `let last`, 119
`let after`), **exactly the same set on `main`** (diffed key for key), all
after a cut that leaves a bracket (`(`, `[`, `[|`, `{|`, `begin`, `b {`)
unclosed — a pre-existing recovery gap, not this change's. Nothing recovers
worse than main; nothing better either.

## Mutations (each reverted with `git checkout`/a backup copy; tree verified clean)

| mutation | caught by |
|---|---|
| M1: drop `Do`/`DoBang` from `at_decl_expr_construct_head` | `diff_do_operand_is_no_assignment_target`, the grid |
| M2: drop the error push in `consume_do_decl_end` | `diff_do_bang_body_closed_before_an_operator`, the grid |
| M3: drop the `Virtual::Do \| Virtual::DoBang` arm of `is_expr_start_at` (the night commit's infix gate) | lib `do_and_do_bang_parse_as_operands`; integration `diff_loop_condition_ending_in_operator_before_do`, `diff_do_operand_is_no_assignment_target`, the grid |
| M4: drop `Token::DoBang` from `raw_after_lparen_starts_expr` | lib `do_and_do_bang_parse_as_operands`; `diff_do_bang_body_closed_before_an_operator`, the grid |
| M5: on that error, swallow tokens up to the `DeclEnd` | **survives** the recovery check: the lex-filter always puts the `DeclEnd` before the next module-level `let`, so it cannot reach one (equivalent for recovery) |
| M6: after the `DeclEnd`, also eat an `OBLOCKSEP` | **survives**: after a `do`'s `DeclEnd` comes the enclosing `let` body's `BlockEnd`, never a module-level separator, so it never fires |
| M7: on that error, swallow to end of file | recovery check: 1,459 declarations newly lost; caught both by the pinned manifest and, with the manifest regenerated under the mutation, by the no-worse-than-`main` base check on its own |

## Commands and results

All under `nix develop --command`, tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

Before the rebase (on `15a59e8`):
- `cargo fmt --all --check`: FAILED (grid file unformatted) → formatted; then ok.
- `cargo test -p borzoi-cst --no-fail-fast`: ok (lib 1,340; integration 4,133 passed, 69 ignored).
- `cargo test -p borzoi-sema --no-fail-fast`: ok (1,923 + 370 passed).
- `cargo test -p borzoi-oracle-harness`: ok.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`:
  FAILED (`needless_range_loop` in the grid) → fixed; then ok.
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst -p borzoi-oracle-harness`: ok.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items`: ok.
- `bash tools/ci/corpus-sweeps.sh cst sema`: every cst and sema step ok
  (parser-corpus-diff: 6,769 files, manifest unmoved). The first run was
  killed by the 2-hour background limit during `infer-extension-damage`;
  re-run alone: ok. No manifest moved.
- `bash tools/cst-grid-base.sh`: first run's rustc SIGKILLed (memory, while
  a sweep ran alongside); re-run with `CARGO_BUILD_JOBS=2`: ok. Only the new
  base file kept; the other base files it rewrote were reverted (they are
  not this change's).

After the rebase (on `f34fcc4`):
- `bash tools/cst-grid-base.sh` (over `f34fcc4`, `CARGO_BUILD_JOBS=2`): ok.
  The new base differs from the `15a59e8` one only in its revision line: the
  same 7,912 keys. Other rewritten base files reverted.
- `cargo fmt --all --check`: ok.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok.
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok.
- both `cargo doc` runs above: ok.
- `cargo test -p borzoi-cst --no-fail-fast`: ok (lib 1,343; integration
  4,148 passed, 69 ignored; the recovery check included).
- `cargo test -p borzoi-oracle-harness`: ok (boundaries.tsv lint included).
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok, no manifest moved.

## Not checked

- `cargo test -p borzoi` (lsp) and the whole-workspace `cargo test`.
- `tools/ci/project-corpus-gate.sh` (the whole-project gate).
- `borzoi-sema` tests and sema sweeps after the rebase (run on `15a59e8` only;
  the seven commits since touch no code this change touches).
- macOS; codex review (the coordinator's).
- Mutation testing via `tools/mutants/` (the mutations above were by hand).

## For a reviewer

- The ticket's defect-2 example is accepted by FCS; see above for the real shape.
- The 72 grid cells worse than main (pre-existing `;`-line recovery gap).
- The 1,304 pinned #1372 prefix cells: unchanged behaviour, left alone on purpose.
- The two manifests are large (grid ~6,000 lines, recovery ~7,900 lines),
  each line a source; the recovery losses are all one pre-existing family
  (unclosed bracket before two declarations).
- The plain `errors.push` rather than `push_in_place_recovery_error` in
  `consume_do_decl_end` (FCS is in an error state there).
- `tools/cst-grid-base.sh` now also runs `diff_do_operand_recovery`, so the
  next base regeneration rewrites its base.
- `let!`/`use!` untouched.
