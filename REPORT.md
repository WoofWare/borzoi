# #2094: round 2, STOPPED: not ready to merge

Branch `claude/unclosed-bracket-keeps-the-let-2094`, one commit, `c2129aa`, on
`a143e35`: your `248a5d538` reworked. **Four tests fail on it**, because it
still loses 253 things `main` gets right. I stopped because the losses kept
coming one after another, which you asked me to report rather than chase.
Your round-1 copy is untouched in `refs/reviews`.

## The four findings

All three parser examples now give exactly FCS's declarations.

1. `use y = 1` then `open System`: fixed.
2. `(a +⏎do ()⏎let z = 2⏎f z`: fixed. **What tells FCS's parser the cases
   apart is whose `ODECLEND` it is.** `do` is a `declExpr`, so after `+`, `::`,
   `,` or `(` it is a legal operand and takes its own `ODECLEND`; the `let` then
   has none (`hardwhiteDefnBindingsTerminator: recover`) and what follows is its
   body. After a complete `a`, or a prefix `-` (which takes a `minusExpr`), the
   `do` is the error, FCS discards through the `ODECLEND`, and that ends the
   `let`. Nine forms probed; all agree with this. In our parser only the infix
   operand wrongly refuses a `do`, which is #1394's gap, so that is recorded at
   that one place (`operand_do_refused`) and can go when #1394 lands.
3. `open X⏎ let y = a⏎ let z = 1 in z`: rejected again, both `let`s kept.
4. The grid: grades every declaration FCS keeps in the broken part, wherever
   FCS starts it (byte 6 for `begin a`). It also pins any source FCS rejects
   that we accept, held to `main`: declarations alone could not see finding 3.

## Does one state fit the grammar? Yes

`ModulePlace` replaces `needs_sep`, `last_definition`, `after_definition` and
`olet_after_definition`:

- `Separated`: anything may follow;
- `AfterDefinition(end)`: only a definition, once this one has ended, until a
  separator (`moduleDefns: moduleDefnOrDirective moduleDefns`);
- `AfterExpression`: nothing.

It needs one more thing than your sketch: *when a definition has ended*
(`DefinitionEnd`). A light `let` ends at its `ODECLEND`, not when its block
closes; a type or exception with a `with` at that's `declEnd`; a raw `let` when
its block closes. `definition_only` is just "the state is `AfterDefinition`".

`main` rejects 919 sources of the new no-separator grid that FCS accepts. An
earlier version of this state got that to 1.

## Why it is not ready: the lex filter

Taking definitions back to back is what FCS's *parser* does. For many of these
FCS still reports FS0058 from its *lex filter*, and ours does not. `main`
rejects them by accident, through the separator error this change removes. The
version that followed the grammar fully accepted 458 sources FCS rejects; I
sampled 77, and every one was rejected only for FS0058 (one also for FS0523).

`decl_sequence_grid_streams.txt` already pins 177 such cells as `fs0058`. One
cause: `offside_pops.rs` pops a `let` that is not light on any offside token,
where FCS's rule matches only `CtxtLetDecl (true, _)`. Correcting just that
made 322 more cells of the stream grid match FCS exactly, none worse, **but
broke valid code** (`[<A>] let x = 1` in a class; 17 tests), so something else
in our filter depends on the pop. I backed it out and did not look further. I
found no open issue for it; I think it wants one, and that it comes first.

Without it I kept `main`'s separator rule for a `let` that is not light at a
body's top level. That is a compromise, and it is where the seesaw is: keeping
the second of three definitions exposes the third.

## Where it stands against `main`

| grid | lines gone | lines added | worse than `main` |
|---|---|---|---|
| `open_bracket_recovery` (44,440 sources) | 3,189 | 15 | 15, all `(-⏎do ()⏎do (1)`: we keep a `let` where FCS has an expression |
| `unseparated_definitions` (10,976, new) | 2,684 | 260 | 205, of which 15 wrong accepts |
| `decl_sequence_grid` | 1,224 | 11 | 11, a `type` after `[<Literal>] let L = 1` in a nested module |
| `rhs_error_grid` | 375 | 30 | 22, `let x = 1` after a `type` or `module` in a nested module |

`bracket_leftovers`, `module_recover`, `nested_module_scope`, `debris`,
`unfinished` and `directive_run` have nothing worse. (The gone/added counts for
existing grids are against round 1's manifests.)

## Options

1. **Fix the lex filter's `let` contexts first**, as its own issue, then this.
   I recommend it: the state then needs no compromise.
2. Land round 1 with only findings 1 to 3 patched. It fixes the issue as filed,
   but keeps the flags, and the wider grid will show more cells.
3. The owner-depth design from your earlier message. The evidence here is that
   ownership *is* the question (whose `ODECLEND`), but that would not add the
   missing FS0058.

## Not done

The full `borzoi-cst` suite, the sweeps and sema on this commit: it is known to
fail. Clippy for `borzoi-cst` and fmt are clean. The #6 merge was not repeated.
The two grids' manifests are about 48,000 lines, much too many; most is the
known swallowing of `type` and `module`. I would cut that before a merge.

---

# Round 1 (superseded): a `let` whose bracket is left open stays a declaration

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
`main`, all #2095. #6's manifest loses 4180 lines and gains 268
(all three-binder groups before `do ()`: we keep `r` as a `let` and `after`
too, where FCS makes `r` an expression; `main` differs from FCS there as well). The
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
