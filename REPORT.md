# Report: #1054, FS0609 for a brace body's first `appExpr` followed by `=`

Branch `claude/brace-body-record-binding-1054`: one commit, **`5670ff2`**, on
`origin/main` at `87e54e3`. It is the narrowed version the coordinator asked
for after the review of `6071ae1` (round 1): **report FS0609 at the `=`, and
leave the tree and the recovery as `main` has them.**

## What the commit does

`parse_app_head_brace`'s computation-expression branch notes an `=` that
directly follows the brace body's first `appExpr`. The `=` must be the next
significant raw token, as for the copy-and-update `with`, and also the
filtered `peek()`. It also notes whether the tokens from the body's start to
that `=` spell a long identifier. After the brace closes, if nothing else in
it reported an error, it reports FS0609 ("Field bindings must have the form
'id = expr;'") at the `=`. Nothing else changes: no `RECORD_EXPR`, no record
tail, no `sole_node_since`, no `SoleNode`. `flat.rs`, `tree_builder.rs`,
`kinds.rs` and `syntax/mod.rs` are exactly as on `main`.

**The error doesn't count as damage.** It goes through the existing
`push_in_place_recovery_error`, the parser's way to report "a construct
FCS's grammar recovers in place". `parse_module_let` counts such errors as
clean, so what follows the binding is recovered as on `main`. No new
mechanism was added.

One caveat: two other places compare `self.errors.len()` without
subtracting in-place errors. They are `parse_let_or_use`'s `bindings_parsed`
(whether to report a missing `in`) and `measure.rs`. A brace with FS0609
inside a `let … in` binding's head could therefore suppress that one
diagnostic. Every other in-place error already behaves this way. The
tree-identity check below covers module-level bindings, not that case.

**The long-identifier exemption is a lookahead** (`long_ident_spans`) over
the filtered tokens from the body's start to the `=`. It reads segments
separated by `.`:
- an identifier;
- `(*)`;
- an operator name via `paren_op_value_len_at`, where a spaced `( * )` heads
  no name;
- an active-pattern name;
- `global` or `base` first.

It skips the lex filter's leading block-start virtual token. The lex filter
swallows the `)` that closes an operator or active-pattern name, so the
filtered stream has none. Both details came up when the first version
exempted nothing: 39 brace-body cells (`{ (+) = b }` and the like) were then
rejected while FCS accepts them.

## Left out (as on `main`)

- **Braces headed by `_.M` or `?x`.** The classifier sends these straight to
  a computation expression without passing through `parse_app_head_brace`.
  The overnight commit rerouted them, but that changes the path the tree is
  built by. So they get no FS0609, and `{ _.M with A = 1 }` stays rejected as
  on `main`. I took them out of `diff_brace_body_first_app_expr_before_equals`'s
  heads, with a comment why. They stay in the recovery grid, where `main`'s
  behaviour is the base: all 96 of the grid's remaining "differs" lines, and
  72 of its 96 remaining "misses FS0609" lines, are these heads.
- **Later fields, and the record path of a long-identifier head.** For
  `seq { a = b; c }` and `seq { a = b; B = }`, FCS reports FS0609 alone; we
  report the record parser's own error. These are the other 24 "misses
  FS0609" lines, as on `main`.
- FS0609 beside another error: none added, as before.
- `( * )`: as on `main`. It is in the brace-body grid's heads, which pass.
- `{ (+) = b }` and the other operator-named fields: FCS reads a record
  there, and `main` and this branch read an equality. That is #1055, which
  needs a tree change.

## The review's findings (round 1, on `6071ae1`)

- **P1** (`let x = seq { f x = b }⏎    let z = 2` loses `z`): **gone**, since
  the error is an in-place one. The grid now has an indented-`let` follower
  (two surroundings). **Mutation:** reporting through `self.errors.push`
  instead makes the grid fail.
- **P2** (a later field with no value reads `y` past the `}`): **gone**,
  since there is no record tail any more. Every cell's tree is `main`'s
  (below).
- **P3** (cuts only at whitespace): **fixed.** The grid now cuts the brace at
  every token end `borzoi_cst::lexer::lex` reads (`seq { _.`, `seq { ?`,
  `seq { (a`, `seq { a.[` and so on), and deduplicates cells that coincide
  across heads.

## The grid

`crates/cst/tests/all/parser_diff_brace_field_equals_grid.rs`:
- **8 heads**: `f x`, `{ a }`, `_.M`, `?x`, `(a)`, `a.[0]`, `a`, `a + c`.
- **6 values**: `b`, nothing, `b; B = c`, `b; B =`, `b; c`, an offside `b`.
- **3 followers**: nothing, ` y`, ` + y`.
- **Cuts at every token end.**
- **7 surroundings**, the indented `let` among them.

That is 1,610 cells. `tools/cst-grid-base.sh` ran this same test code over
`main`'s parser to write the base. Each cell yields:

- **Verdict:** a line if our verdict, or our tree where both accept, differs
  from FCS's.
- **FS0609:** a line if FCS reports FS0609 and no other error, and we don't
  report exactly one error, FS0609, over the same span. (Added
  `common::fcs_error_count`.)
- **Lost declarations:** a line for each declaration FCS keeps that we lose
  (not the header).
- **Tree:** a hash of our tree (FNV-1a of the debug tree). The hash lines go
  only into the base check, not the manifest.

Every line must be in the base. So every cell's tree must hash to `main`'s:
the error is the change's whole effect. That is the "same tree as with the
check turned off" test, against `main` itself.

**Results:**

| | `main` (base) | this branch |
|---|---|---|
| differs from FCS, which rejects it | 288 | 96 |
| misses FS0609, which FCS reports alone | 240 | 96 |
| loses a declaration | 82 (all with an indented `let` follower) | the same 82 |
| tree hashes | 1,610 | all equal to `main`'s |

**For the cells both parsers reject,** I graded our recovered tree against
FCS's with the recovery oracle. This was a one-off measurement, not in the
commit: **182 `exact`, 1,244 `outside-damage`, 0 `divergent`.**

The 82 losses are `main`'s. For example, `let x = seq { (a) = b; B = c⏎    let z = 2⏎let y = 3`
loses `y`. This change doesn't touch them, and none is #2091, #2094, #2095 or
#2096 as their issues describe them (no stray `;` line, no unclosed bracket
before a `do`).

## Mutations

- **Plain error instead of in-place** (`self.errors.push`): the grid fails
  (P1's class).
- **The check turned off** (`if false && …`): the grid's manifest no longer
  matches.
- **The exemption missing** (as first written, before the virtual-token and
  `)` fixes): 39 cells of `diff_brace_body_first_app_expr_before_equals`
  fail with "we reject, FCS accepts".

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `cargo test -p borzoi-cst --lib brace_body` | 4 passed |
| `cargo test -p borzoi-cst --test all -- parser_diff_brace_field_equals_grid:: parser_diff_brace_body_grid::` | first: 39 cells "we reject, FCS accepts" (exemption); then 14 cells on `_.M`/`?x` (removed from that sweep); then ok |
| `tools/cst-grid-base.sh` | twice failed (a stale base, then duplicate cells); third run wrote the base; the other seven base files reverted (stale on `main`, not this change's) |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1347, all 4171 (70 ignored); print 55 + 5; sema lib 370, all 1923 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok, `infer-extension-damage`'s full sweep included |

Disk ran out twice in this container; I cleared build caches. No result
above depends on a run that hit it.

## Not checked

- `main` has since moved to `bf50daf`. Its cst change is #2161 (the lex filter can
  record each token it swallows). This commit cherry-picks onto it without
  conflict (checked in a throwaway worktree), but I have not built or tested
  it there; the coordinator does the rebasing.

- The whole-project gate and `cargo test -p borzoi`.
- Whether `( * )` before `=` gets FS0609 here: as on `main`.
- An FS0609 brace inside a `let … in` binding's head (the caveat above).
