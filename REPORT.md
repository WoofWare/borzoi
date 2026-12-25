# #2094: a `let` whose bracket is left open stays a declaration

Branch `claude/unclosed-bracket-keeps-the-let-2094`, one commit,
`6354c06`, on `origin/main` at `c20054f`. `main` has since moved by four
commits; it merges cleanly with `a143e35`, and I have not re-run
anything on that.

## What decided it

`parse_module_let` read any expression starter directly after a module
`let`'s layout `ODECLEND` as the `let`'s body. A `do` line inside an open
bracket gets its own `ODECLEND`, and the `let` on the line after arrives as
a raw `LET`, so `let v = (a⏎do ()⏎let after = 2` became one `let … in`.

FCS's productions (`pars.fsy`, read from the copy in the Nix store):

- `moduleDefn: … hardwhiteLetBindings %prec decl_let` against
  `declExpr: hardwhiteLetBindings typedSequentialExprBlock`. `LET` has a lower
  precedence than `decl_let`, so on it yacc reduces to the definition. The
  raw `LET` then opens `moduleDefn: … defnBindings`.
- `moduleDefns: moduleDefnOrDirective moduleDefns`: no separator between
  definitions, and an expression is not one.

Our parser now follows those in `decls.rs` and `expr_atom.rs`:

1. After the `ODECLEND`, a raw token that begins a module declaration
   (`begins_module_decl`) is never the body. The raw stream is read because
   the lex filter swallows `type` and `module`.
2. The declaration loop takes a raw `let` after a module `let` that ended at
   its `ODECLEND`, at any block depth.
3. It takes an `OLET` straight after any definition, at the body's top level.
4. A `let` reached by 2 or 3 is a definition only: no `in` body.

**These came one after another.** 1 and 2 fix the issue. 3 was needed because
1 made us keep a `type` that `main` dropped, after which `let x` was lost
(`nested_module_scope`). 4 was needed because 3 accepted
`open System⏎ let x = 1 in ()`, which FCS rejects (`decl_sequence_grid`). My
first version of 2 (after *any* `ODECLEND`) was too broad, and
`decl_sequence_grid` caught that too. It ended there: each is one of the two
productions above, and no grid is worse than `main`. That is my reason for
finishing it rather than stopping, and it is the thing to challenge.

## #6 merged with this

**None of the 2,244 are left.** I merged `6354c06` with
`claude/bang-binders-with-in-6` (`8d510a4c4`) in a throwaway worktree, not
pushed, and ran `recover_bang_binder_grid_keeps_declarations` with its
manifest regenerated. It passes and reports 62,280 cells, 88 worse than
`main`, all #2095. #6's manifest loses 4180 lines and gains 268. The
only conflict was the list of tests in `tools/cst-grid-base.sh`.

## What gets better

Lines removed from existing manifests: `rhs_error_grid` 708,
`module_recover_grid` 334, `nested_module_scope` 88, `decl_sequence_grid` 40,
`debris_grid` 18.

**Lines gained: 20.**

- `nested_module_scope`, 19: each is a declaration `main` lost
  (`ours in nowhere`, checked one by one) that we now keep, in another module
  than FCS's.
- `directive_run_grid`, 1 (one line replaced):
  `cr-after-1 ["#if !U", "#endif"]` goes from `errors` to `we-accept errors`.
  Our tree now has FCS's two `let`s. FCS's only error is FS1171 on the
  directive line (`#if` ended by a lone carriage return), which we never
  raise; `main` agreed on the verdict only because of its wrong `let … in`.
  **So one source FCS rejects is newly accepted.** The missing FS1171 is its
  own gap and I left it.

`parser_corpus_diff` and every other corpus manifest are unmoved.

## The new grid

`parser_diff_open_bracket_recovery`: 5 heads × 8 openers × 11 contents × 9
followers × 4 second followers, 14,520 combinations, about 15 s, no sampling,
so no `ci.yml` line is needed. No `do` operand is what it is about, though
`do f` is one of the contents. The first declaration is graded, header units
are left out, and clean sources are held to FCS's verdict and tree.

I cut the second follower from nine kinds to four, which took the two
manifests from about 19,000 lines to 6,974. On `main` it loses 345
declarations that this change keeps (183 first declarations, 162
`let after = 2`).

Still pinned, and not this issue: a `type` or `module` line inside an open
bracket is swallowed (most of the manifest), and `let v = (a +⏎do ()⏎printfn "x"`
loses `v`, as on `main`.

## Mutations

Each undone separately, run over the recovery grids, and restored:

| undone | caught by |
|---|---|
| 1, the lookahead | the new grid, `module_recover`, `debris`, `nested_module_scope`, `rhs_error`, `directive_run` |
| 2, the raw `let` | the new grid, `module_recover`, `nested_module_scope`, `rhs_error` |
| 3, the `OLET` | `module_recover`, `decl_sequence`, `nested_module_scope`, `rhs_error` |
| 4, definition only | `decl_sequence` |

The new grid alone does not catch 3 or 4; the existing grids do.

## Checks

All under `nix develop`, tests under `setpriv` with `dac_override` dropped.

- First full `cargo test -p borzoi-cst`, on the too-broad version of 2:
  FAILED, 6 tests, and the `recovery` sweep failed. Those failures are what
  led to the changes above.
- On the final parser: `cargo test -p borzoi-cst` ok (1,343 and 4,143
  passed); `corpus-sweeps.sh cst` ok, all 13 steps; `cargo test -p
  borzoi-oracle-harness` ok; `cargo fmt --check`, workspace clippy, the
  featureless cst clippy and both doc runs ok.
- `cargo test -p borzoi-sema` ok (1,923 and 370 passed); `corpus-sweeps.sh
  sema` ok, all 8 steps.
- After those cst runs, only the new grid changed (the smaller second
  follower, one doc line). I re-ran the recovery groups with it, not the whole
  suite. On the final commit I repeated `cargo fmt --check` and clippy for
  `borzoi-cst`: ok.

## Not checked

The lsp tests, the whole-workspace `cargo test`, `project-corpus-gate.sh`,
macOS, and codex (yours).
