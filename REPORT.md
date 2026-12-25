# Report: port of #1419 (unclosed-`begin` key)

**Commit:** `d34b194037b72e86d74ecb39638a1605c48a0d3e` on `claude/unclosed-begin-key-1419`,
one commit on top of `origin/main` at `15a59e8`. Every check below passed.

This report replaces this branch's earlier one, which said the port was blocked. That report
was pushed before the work was done, against the brief's "push the report branch only once";
the user then answered it in chat ("Port engine first"), and what follows is what came of that.

## What changed from the overnight commit, and why

The overnight commit `5010d2de6` keyed FCS's declaration that opens with an unclosed
`begin` at the `begin`, and found which declaration that was with FsYacc's reconstructed
engine (`parser::fsyacc`). Two things are wrong with that on today's `main`:

1. **The engine isn't on `main`.** It comes from five unlanded #2 commits
   (`185a57b`…`978b2d2` on `origin/claude/night/train-cst`). At the user's direction ("Port
   engine first") I ported them separately to `claude/fsyacc-engine-2`, with a report on
   `claude/cloud-report/fsyacc-engine-2`. **This branch does not depend on that one.**
2. **The review's defect is real and structural.** After an earlier error the engine can drop
   the `begin` expression that both FCS and we keep, so nothing gets rekeyed and the relation
   reports a false divergence at the body (`type U =⏎  | A⏎  type T = int⏎begin x⏎`: FCS
   `Expr@36`, ours `Expr@30`). A fallback for when the engine misses would be a second
   mechanism layered on the first.

**The rule instead (FCS's record only, never our tree):** FCS's
`BEGIN typedSequentialExpr recover` (pars.fsy:5595) reports FS0553 "Unmatched 'begin'"
at `rhs parseState 1`, which is the `begin` token, and no other rule reports 553. A module's
`begin` reports 539 instead. Its tree is `exprFromParseError body`. So:

> FCS's `Expr` declaration whose expression is `FromParseError` is keyed at the nearest
> FS0553 `begin` before it, when no FCS unit starts between them and no FCS declaration
> holds the `begin`. A run of `begin`s that directly follow one another (`begin begin x`)
> keys at the first. A module header is never read as holding a `begin` (FCS ranges it on
> to its first declaration). The 553 span is mapped back through `#line` as the error
> spans already are, and only a candidate that is a `begin` token counts.

Because only FCS's keys move, and only on FCS's own evidence, the rule cannot make our parser
look right: wherever ours starts the declaration, it is compared with FCS's at the `begin`.

I first tried a looser version: the first FCS unit after any uncovered 553, if it is an `Expr`.
Probing found two false divergences with it. FCS drops a whole declaration that holds a `begin`
(`[<A(begin 1)>]⏎module N =⏎    x⏎y`) and keeps the plain `y` after it. That is where the
`FromParseError` and "nearest" conditions come from.

Otherwise the port keeps the overnight change:
- It deletes `unclosed_begin_body_start`, `impl_decl_unclosed_begin` and `Unit::unclosed_begin`.
- The grid's key check covers every body.
- The overnight engine-specific test (`two_declarations_in_one_begin_keep_their_starts`) is
  replaced by the guard test below.
- `fsyacc_units.rs` is not on `main`, so its edit was dropped.
- `key_unclosed_begins_at_the_begin` now takes `(fcs, json, source, parse)`, not symbols and
  a language version. `grade_units` is new: `grade` with our units supplied, for the
  misplacement test.

## Conflicts

`git cherry-pick 5010d2de6` onto `origin/main`:
- `crates/cst/tests/all/fsyacc_units.rs`: modify/delete, since the file isn't on `main`.
  I removed it from the change.
- The other six files applied cleanly. I then rewrote the engine-based keying as described
  above.

## Manifest movement

`crates/cst/tests/manifests/debris_grid.txt` loses 5 lines, the same 5 the overnight commit
removed:
- `-> foo ;; begin | divergent`
- `_ foo ; begin | divergent`
- `_ foo ;; begin | divergent`
- `private foo ; begin | divergent`
- `private foo ;; begin | divergent`

In each cell the stray's line ends with `begin`, and its body is the next line's
`let after = a`. FCS starts its recovered `Expr` at that body and we start ours at the
`begin`, so these were false divergences. Their `… | loses `let after = a`` lines stay,
because that check reads FCS's raw starts. No other manifest moved, `recovery_sweep`,
`parser_corpus_diff` and `unclosed_begin_grid` included.

## New tests

- `parser_diff_unclosed_begin_grid::an_earlier_error_does_not_split_an_unclosed_begin`:
  each of the grid's 128 `CLASS_BODIES` in an unclosed `begin`, after each of 8 earlier
  errors (1024 cells). The errors are:
  - the review's undented union case;
  - `let x =` and `type =` with nothing after;
  - an unfinished infix;
  - a stray `)`;
  - an attribute with nothing after it;
  - a nested module with an unfinished `let`;
  - `let a = 1 in` with no body.

  In every cell, FCS's declaration is an `Expr` keyed at the `begin` (when FCS keeps
  anything from the `begin` on), and the relation reports no offender from the `begin` on.
  An unclosed `(` is left out, with the reason in the code: FCS reads the `begin` into its
  pattern and reports no 553, so three of those cells diverge for parser reasons (ours spills
  `b` in `begin a; b`), not keying ones. Exploring with no prefix and with the unclosed `(`,
  1280 cells in all, gave 848 exact, 429 outside-damage and only those 3 divergent.
- `parser_diff_unclosed_begin_grid::a_declaration_moved_off_its_begin_is_reported`: the
  other side of the brief. For every body, with no prefix and after each earlier error, our
  declaration is moved from the `begin` to FCS's raw start (the body), and the result must be
  `Divergent`. This is claimed only where that start is outside the damage, because the
  relation compares no start inside damage, and that was already so on `main`.
  Fifteen bodies start inside it: unfinished `fun`, `fun x ->`, `if`, `if a`, `let`,
  `let x =`, `let x = 1`, `try a` and `while`, unclosed `(`, `[`, `[|`, `{` and `<@`, and
  `-?x`. The test asserts that at least half the cells were moved.
- `common::recovery::each_rule_of_the_begin_key_holds`: one file per rule, comparing FCS's
  keyed units with ours key by key. The verdict can't see these, because an unclosed `[`
  starts inside its own damage. The files:
  - `let a = (begin 1)⏎[1`
  - `begin begin x`
  - `module A =⏎    begin begin x⏎module B =⏎    y`
  - `[<A(begin 1)>]⏎module N =⏎    x⏎y`
  - `…⏎begin y`
  - `…⏎let b = 2⏎[1`
  - `  [1⏎# 1 "a.fs"⏎begin y`

## Mutations (each tried, then reverted)

Groups run: `parser_diff_unclosed_begin_grid::`, `common::recovery::` and
`parser_diff_recovery::` (66 tests). The unmutated baseline passes.

| mutation | caught by |
|---|---|
| M0 no rekey (the change undone) | 7 tests: the 4 grid tests, `diff_unclosed_begin_grid`, `an_unclosed_begin_is_keyed_under_the_files_own_symbols`, `each_rule…`, `recover_debris_grid_matches_fcs` |
| M1 `begin` inside a declaration not excluded | `each_rule_of_the_begin_key_holds` |
| M2 no `begin begin` run | `each_rule…`, `an_earlier_error…`, `unclosed_begin_keys_agree_where_trees_do` |
| M3 a unit between `begin` and `Expr` not excluded | `each_rule…` |
| M4 `FromParseError` not required | `each_rule…` |
| M5 nested-module header counted as holding | `each_rule…` |
| M6 earliest `begin` instead of nearest | `each_rule…` |
| M7 non-`begin` `#line` candidates kept | `each_rule…` |
| M8 top-level module header counted as holding | 5 tests, including `diff_unclosed_begin_grid` and the misplacement test |

M1, M3 and M7 survived the first version of `each_rule…`, which checked verdicts. Checking
keys kills all three.

## Commands run (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

All with `CARGO_TARGET_DIR` shared with the engine checkout.
- `cargo fmt --check`: ok
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`: ok
- `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items`: ok
- `cargo test -p borzoi-cst`: ok (1340 unit, 4133 integration passed, 69 ignored)
- `bash tools/ci/corpus-sweeps.sh cst` (outside the devshell, under setpriv): ok, all 13 steps
  (parser-corpus, parser-corpus-diff, feature-gates, version-dependence, print-roundtrip,
  recovery, decl-sequence-streams, flat-tree, facade-properties, panic-fresh-seed,
  layout-perturbation, utf16-width, ident-class)
- Exploration and mutation runs of the groups above, as described.

## Not checked

- `sema`/`lsp` tests and their sweeps, and `project-corpus-gate.sh`. This change is test code
  in `borzoi-cst` only, and no product code moves.
- macOS. Everything ran on Linux, and no manifest showed a platform difference.
- Codex review, which the brief leaves to you.

## For the reviewer

- The rule rests on two facts about pars.fsy (FCS pinned by `fcs-dump`): only
  `BEGIN typedSequentialExpr recover` reports 553, and it reports it at the `begin`. If an
  FCS bump adds another 553 reporter, `each_rule…` and the grid tests are where it would show.
- Known gap, which fails loudly: an unclosed `begin` FCS keeps as an operand of a larger
  module-level expression, where the top expression isn't `FromParseError`, is not rekeyed,
  so it would be reported as a divergence. None is in the grids or the corpus.
- I wrote the commit's `Co-Authored-By` line with the model that did the work (Opus 5.5),
  not the brief's literal "Opus 5.6".
