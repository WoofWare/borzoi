# Report: #1054, a brace body's first `appExpr` followed by `=` is a record binding

Branch `claude/brace-body-record-binding-1054`: one commit, **`46af913`**,
on `origin/main` at `3811aca`.

The coordinator asked for this branch to sit on `main` and not on #1057. I
first cut it from `6393b68` (#1057's port), as the brief said, then rebased it
onto `main` with `git rebase --onto origin/main 6393b68` and force-pushed it
with a lease.

## The port

`b41d2ef75`, the change already moved onto the `main` of 24 December, was
reachable through `refs/reviews/claude/a-brace-body-s-first-1054/1`. The
`claude/a-brace-body-s-first-1054` branch itself is gone. I cherry-picked
`b41d2ef75`, not the overnight `c0573a733`.

**Conflicts:**
- `crates/cst/tests/all/parser_diff_brace_body_grid.rs`. #2030 (`{ new T }`
  takes no argument from past its brace) had added `TYPE_SHAPES`,
  `AFTER_TYPE_SHAPE` and `TYPE_CONTEXTS` beside `KNOWN_CONTEXT`, the list of
  #1054's known divergences that this change deletes. I kept #2030's three
  tables and dropped `KNOWN_CONTEXT`. `TYPE_CONTEXTS`' doc pointed at
  `KNOWN_CONTEXT`; it now says the builder's body starts with `yield`, so the
  brace is not the body's first expression, which
  `diff_brace_body_first_app_expr_before_equals` grades.
- `tools/cst-grid-base.sh` on the rebase onto `main`: #1057's grid line came
  out, and this change's grid line went in.

**Does the argument still hold?** #2030 changed how a constructed type reads
up to its brace (`peek_starts_aftertype_arg` asks
`at_swallowed_seq_closer`). That is a different path from
`parse_app_head_brace`, so the change still fits. #2030's own test
(`a_constructed_type_takes_no_argument_from_past_its_brace`) and the whole
brace-body grid pass on the port. The brief asked whether #2030's helper
answers the finding. Not as it stands, since it guards only a constructed
type's argument. But the same idea does: look at the raw stream, where the
swallowed `}` is still visible.

## The finding: a field with no value reads on past its own `}`. Real, fixed by narrowing

**Reproduced.** I first held `seq { f x = } y` to FCS's recovered tree, but
`main`'s tree isn't `exact` there either (both are `outside-damage 1/1/2`), so
that test can't tell the port from `main`. Instead the test
`a_missing_value_stops_at_its_own_brace` checks what the finding names. The
brace's node must end at its own `}`, and every error must lie inside the
brace. That holds on `main`, and it is FCS's shape: the record ends at the
`}`, and `y` is the outer application's.

On the port as cherry-picked it failed: "`let x = seq { f x = } y`: the
brace's node runs past its `}`". Our tree had `RECORD_FIELD` → `IDENT_EXPR`
holding `ERROR "}"` and then `y`, and the error "unexpected end of input
inside record expression; expected `}`" at the end of the file.

**Fix, following the coordinator's rule ("keep what `main` does there").**
`field_equals_follows` no longer takes an `=` whose next significant raw
token is `}`. Such a brace goes down the computation-expression path, as on
`main`. That `}` can only be this brace's own: the `=` directly follows the
first `appExpr`, so nothing opened between them. The test now passes for the
heads `f x`, `{ a }`, `_.M`, `?x` and `(a)`, each followed by ` y`, ` + y` or
a new declaration. The same check fails on `main` itself for the
long-identifier head (`{ a = } y`). That is the record parser's own value
parse, which reads past the `}` there too. I left it alone, as the
coordinator asked, and left that head out of the test.

**Not covered: later fields.** A field after the first with no value
(`seq { f x = b; B = } y`) goes through the record's bindings tail, which
`main` uses for `{ a = b; B = } y` too. It reads on past the `}` there in the
same way. The grid below shows this loses no declaration.

## The recovery grid

New: `crates/cst/tests/all/parser_diff_brace_field_equals_grid.rs`.
- **8 heads**: `f x`, `{ a }`, `_.M`, `?x`, `(a)`, `a.[0]`, the long
  identifier `a` and `a + c`.
- **6 values**: `b`, nothing, `b; B = c`, `b; B =`, `b; c`, and an offside
  `b`.
- **3 followers**: nothing, ` y`, ` + y`.
- **Each brace with no follower cut short at the end of every token.**
- **5 surroundings**: nothing or `let a = 1` before; `let z = 2`, a stray `;`
  line then `let z = 2`, or `do ()` after; and a stray `;` line before.

A cell whose verdict or tree differs from FCS's, and each declaration FCS
keeps that we lose (the first included; not the header), is pinned in
`tests/manifests/brace_field_equals_grid.txt`. Each must also be in
`brace_field_equals_grid.base.txt`, which `tools/cst-grid-base.sh` produced
over `main`'s parser (at `5041286`; the parser hasn't changed up to
`3811aca`). The grid is in that script's list, and its row is in
`boundaries.tsv`.

**Result:**
- On `main`: 288 cells where FCS rejects and `main` differs (the FS0609
  cases this change exists for), and no lost declaration.
- On this branch: an **empty** manifest. Every cell agrees with FCS's
  verdict, and its tree where both accept, and no declaration is lost.
- None of #2091, #2094, #2095 or #2096 shows up in this grid.

## Mutations

- **The new guard taken out** (the port as cherry-picked): the test
  `a_missing_value_stops_at_its_own_brace` fails, as above.
- I did not re-run the other three mutations from the overnight commit's
  message (the `=` branch, the long-identifier exemption, the `?x`
  first-leaf check). Their tests are unchanged and pass. Two signs the `=`
  branch is caught without it: the grid's 288 base cells would have to
  agree with the branch for its manifest to stay empty, and
  `diff_brace_body_first_app_expr_before_equals` grades the FS0609 cases.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `tools/cst-grid-base.sh` | first run: no space left on device (cleared `target/*/incremental` and `target/doc`); second run wrote the new base; the other seven base files reverted (stale on `main`, not this change's) |
| `cargo test -p borzoi-cst --test all -- parser_diff_brace_field_equals_grid:: parser_diff_brace_body_grid::` | before the guard: `a_missing_value…` FAILED; after: ok, manifest empty |
| `cargo test -p borzoi-cst` (stacked on #1057, before the rebase) | lib 1349; all 4174 passed, 70 ignored |
| after the rebase onto `3811aca`: `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1347, all 4170 (70 ignored); print 55 + 5; sema lib 370, all 1923 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok, `infer-extension-damage`'s full sweep included |

## Not checked

- `main` has since moved to `64770f9` (#2134, #2135: sema and lsp only, nothing
  in cst). I didn't rebase, since the coordinator does the rebasing.

- The whole-project gate and `cargo test -p borzoi`: the brief asks for
  those only on the last branch.
- Whether `( * )` as a head still gets FS0609 here. It is in
  `parser_diff_brace_body_grid`'s heads, which pass.

## For the reviewer

- The guard sits in `field_equals_follows` and uses the raw stream, which is
  #2030's idea, not its helper.
- The heads FCS reads past the brace body (`if a then c`, `fun x -> x`,
  `lazy a`) are still left out, for #1058, as in the overnight commit.
- `Co-Authored-By: Claude Opus 5.5`: this session runs on 5.5.
