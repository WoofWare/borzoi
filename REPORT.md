# #1323: glued list pattern heads, a port onto `main` (round 2, narrowed)

- **Commit:** `d4d3881` on `claude/glued-list-pattern-1323`, one commit on
  `origin/main` `7ba24c3` ("assembly: parsing an assembly copies at most a fixed
  multiple of the file (#1340) (#2211)").
- **Replaces:** `6736b85` (the coordinator's signed copy of my `6f6cbc3`), which
  review round 1 (`refs/reviews/claude/glued-list-pattern-1323/1`, "patch is
  incorrect", 5 findings) rejected. The credit line is kept.
- **Not done here:** codex review (left to the coordinator); a pull request.

## The claim, narrowed as directed

Outside a member head, a list glued to a pattern (`let f[x] = …`,
`| Some[a] -> …`, `fun x[b] -> …`) is a curried argument, as FCS reads it. In
a member head (plain, operator, active pattern, accessor, constructor argument),
the glued list is read exactly as `main` reads it. Members wait for #2137
(`claude/member-without-block-2124a`).

## What changed since round 1

1. **The member condition is gone.** I removed `glued_list_ends_member_head`,
   `sweep_member_curried_arg_pats` and `sweep_curried_arg_pats_with`. Instead
   there is one flag, `Parser::in_member_head`. `decls_member.rs` sets it around:
   - the member head pattern (`parse_member_head_pat`);
   - the accessor's argument sweep;
   - the constructor's `new(…)` argument.

   `is_adjacent_app_marker` (now a method) accepts `HighPrecedenceBrackApp` only
   when the flag is clear. In a member head, the code is therefore `main`'s code
   path, with no lookahead at all. This answers the four findings about
   `glued_list_ends_member_head`:
   - **no body:** `member this.M[b] : int` keeps the next `let`;
   - **a valid argument after the list:** `member this.M[b] x = 1` is
     rejected, as on `main`;
   - **the quadratic scan:** gone with the lookahead;
   - **operator members:** they lose nothing.

   All four review sources are in the grid, held to `main`.
2. **The accessor rules for glued lists are gone.** That is
   `parser_diff_accessor_rules.rs` back to `main`, and the unit test
   `property_name_with_glued_list_before_accessor_is_refused` removed. They
   only applied inside members, which now read as `main`.
3. **FS0584's place (the P3).** For `let f x[b] = 1`, the "Successive patterns
   should be separated by spaces or tupled" error is now reported at `x`, the
   argument before the list. This matches FCS's `rhs parseState 1` in
   `atomicPattern HIGH_PRECEDENCE_BRACK_APP atomicPatterns` (pars.fsy:3833). The
   unit test checks the span (`6..7`).
   - The paren form (`let f x(b)`) still reports at the `(`, as `main` does.
     FCS reports that one at `x` too. This is a pre-existing divergence, and I
     left it outside the claim.
4. **Lambdas.** `fun x[b] -> 1` reads a glued list too (`parse_fun_expr`'s
   argument loop, via `skip_glued_list_marker`), with FS0584 at `x`. There is a
   unit test (span `12..13`) and a grid row.

## The grid

`parser_diff_glued_brack_pat_grid.rs`:
- **`glued_brack_pattern_grid`**: the non-member heads × 7 list patterns
  (`[b]`, `[]`, `[b; c]`, `[_]`, `[1]`, `[(a, b)]`, `[|b|]`). The non-member
  heads are:
  - `let f`, `rec`, `inline`, `private`, ``` ``f`` ```, `M.f`, `f x`, `x` after
    an argument;
  - a local `let`;
  - match arms `Some` and `A.B`;
  - `function` and `fun`;
  - a class `let`.

  It checks the verdict and the tree against FCS, and the trees of rejected
  sources too.
- **`glued_brack_pattern_recovery_is_mains`**: every head, member or not, × 3
  lists × 3 cuts × 4 surroundings (first, after a `let`, after `;;`, before
  `do ()`). It also covers the four review sources:
  - a typed member without a body;
  - a member with an argument after the list;
  - an operator member without a body;
  - 800 unfinished member heads, the quadratic case.

  Graded on the verdict, the accepted tree and the declarations kept. It is held
  to `glued_brack_pat_recovery.base.txt`, generated over `main` by
  `tools/cst-grid-base.sh`, and to its exact manifest. A non-member source that
  FCS accepts and we don't is a hard failure.

The base has 180 lines and the manifest 84. **The manifest is a strict subset of
the base.** Every member line is identical to `main`'s. The lines only the base
holds are non-member cells that `main` gets wrong and the branch now gets right.
The review source "member with an argument after the list" is in both, as
`fcs-accepts we-reject`. The other three sources have no grade in either: they
match FCS's verdict, and keep everything that `main` keeps.

The base was regenerated over `5a99959` (after #2189) and over `7ba24c3` (after
#2204), both cst parser changes. Each time only its revision header changed.

## Manifests that moved, each explained

Only `tests/fsharp/core/quotes/test.fsx` moves. It matches on
`NewTuple[Var(vf2);Var(vg2)]` and `NewTuple[Int32(1);Int32(2)]` (lines 257
and 262). Those are glued list arguments in match arms, which now parse as FCS
reads them.

| manifest | line | why |
|---|---|---|
| `parser_corpus` | `quotes/test.fsx errors` removed | the file now parses clean |
| `parser_corpus_diff` | `quotes/test.fsx … 965/965/967` removed | it matches FCS, so it leaves the worklist |
| `print_roundtrip_corpus` | `parse errors` → `kept=314 dropped=583` | it parses, so the round trip grades it |

In round 1, three other lines moved because of member heads:
- `RelaxWhitespace2.fs` (`static member F[…]`): `parser_corpus_diff` 344→345,
  and `infer_corpus_dump` 42→49;
- `ParamArrayInSignatures.fsx@391` in `recovery_sweep`.

With members back to `main`, the sweeps showed those three lines returning to
`main`'s exact values. So the commit no longer touches `recovery_sweep.txt` or
`infer_corpus_dump.txt`, and round 1's census of RelaxWhitespace2 no longer
applies.

## The random check (perturbation)

Scratch tooling, not committed: an ignored test that parses a list of files and
writes the verdict and the kinds and lines of the kept top-level declarations. A
Python driver makes small changes, one per file:
- delete, repeat or swap a token;
- shift a line one or two columns;
- cut the file short.

Half the changes are near a glued `[`. Seeds:
- 133 corpus files that contain a glued pattern list;
- 2300 sources from this grid.

Each file is compared across FCS (fcs-dump), `main` (a worktree with its own
target directory) and the branch.

- **350,000 mutants** in about 28 minutes. The branch is **better** than `main`
  on 1,988 files and **worse** on 184.
- **All 184 are `main`'s own reading of the spaced form.** For each, I replaced
  the glued `x[` with `x [` and parsed that with `main`. In every case, `main`'s
  verdict and kept declarations on the spaced form equal the branch's on the
  glued one. The glued form now reads as `f [x]` does. These are existing
  faults, now reachable from the glued spelling, not new ones. Their classes:
  - **An indented first declaration:** ` let M.f[] = 1⏎let after = 2`. FCS
    accepts; we lose both `let`s, as `main` does with ` let M.f [] = 1`.
  - **A member offside by one column after a class `let`:** FCS rejects; we
    accept, as `main` does for the spaced form. For example:

    ```
    type T() =
        let f[1] = 1
          member _.M = 1
    ```
  - **A member without `=` after a class `let f[…]`:** we lose the `do ()`
    after it.
  - **An indented `let after` after a type.**

  I report these and did not fix them: fixing them is outside the glued-list
  claim.
- The perturbation ran on the tree of `647768d`. Since then only manifests have
  changed, and the rebase brought no cst change.

## Commands and results

All were run through `nix develop --command`, with tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

**On the WIP branch over `57b1297`** (the same code as the commit):
- `bash tools/cst-grid-base.sh`: ok. I kept `glued_brack_pat_recovery.base.txt`
  and reverted the other 8 rewritten bases (see the notes).
- `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all --
  parser_diff_glued_brack_pat_grid::`: ok. That gave the 84-line manifest.
- `cargo test -p borzoi-cst --lib -- parser::tests::patterns`: ok, 85 passed.
- `cargo test -p borzoi-cst --test all -- parser_diff_glued_brack_pat_grid::
  parser_diff_accessor_rules::`: ok.
- `cargo test -p borzoi-cst`: ok. Lib 1353 passed; `all` 4185 passed, 72
  ignored.
- `cargo test -p borzoi-sema`: ok. 370 passed; `all` 1924 passed, 40 ignored.
- `cargo test -p borzoi-print`: ok. 55 + 5 passed.
- `bash tools/ci/corpus-sweeps.sh cst sema`: rc 1. Three steps failed on exact
  manifests:
  - `parser-corpus-diff`: RelaxWhitespace2 345 → 344;
  - `recovery`: ParamArrayInSignatures@391, exact → outside-damage;
  - `infer-corpus-dump`: RelaxWhitespace2 49 → 42.

  Each is round 1's member move returning to `main`'s line exactly (checked
  with `git grep` on `origin/main`). I restored those lines from `main` rather
  than regenerating. All other steps passed.

**After squashing and rebasing onto `73edd2c`** (clean: main's three new
commits touch sema, lsp, syntax-wire and astgen, not cst's parser):
- `cargo fmt --check`: ok.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok.
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
  --document-private-items` for `-p borzoi-cst`, `-p borzoi-oracle-harness` and
  `-p borzoi-sema`: ok. The same for cst without features: ok.
- `cargo test -p borzoi-oracle-harness --lib hostile`: ok, 85 passed.
- `cargo test -p borzoi-cst`: ok. Lib 1353 passed; `all` 4190 passed, 73
  ignored.
- `cargo test -p borzoi-sema`: ok. 370 passed; `all` 1925 passed, 40 ignored.
- `cargo test -p borzoi-print`: ok. 55 + 5 passed.

**After rebasing onto `5a99959`.** This brings in #2189 (cst: the
uppercase-led name classification, a parser change), #2192 (sema), #2187 and
#2186 (lsp). The rebase was clean.
- The first run of the checks below failed on every step because the disk was
  full ("No space left on device"; the base script also exited 1). I freed
  space by deleting the perturbation mutants and `target/debug/incremental`,
  and reran everything.
- `bash tools/cst-grid-base.sh`: ok. The glued base changed only its revision
  header (now `5a99959`), which the commit takes. I reverted the other 8
  rewritten bases.
- `cargo test -p borzoi-cst --test all -- parser_diff_glued_brack_pat_grid::`:
  ok.
- fmt, workspace clippy, cst lib clippy and `hostile`: all ok.
- `cargo test -p borzoi-cst`: ok. Lib 1355 passed; `all` 4193 passed, 73
  ignored.
- `cargo test -p borzoi-sema`: ok. 370 passed; `all` 1925 passed, 40 ignored.
- `bash tools/ci/corpus-sweeps.sh cst sema`: **rc 0, every step ok**. No
  manifest moved beyond those this commit records.

**After rebasing onto `9f8a24a`.** This brings in #2194 (a new `generator`
crate, plus a cst test group and `boundaries.tsv` rows), #2202 (msbuild) and
#2203 (lsp). None touches cst's parser or sema. The rebase was clean.
- fmt, workspace clippy and `hostile`: ok.
- `cargo test -p borzoi-cst`: ok. Lib 1355 passed; `all` 4202 passed, 73
  ignored.

**After rebasing onto `7ba24c3`** (the final base). This brings in #2204 (cst:
digit separators decided by the lexer; it touches the lexer and parser), #2210
(lsp) and #2211 (assembly). The rebase was clean.
- `bash tools/cst-grid-base.sh`: ok. The glued base changed only its revision
  header (now `7ba24c3`), which the commit takes. I reverted the others.
- fmt, workspace clippy, cst lib clippy and `hostile`: ok.
- `cargo test -p borzoi-cst`: the first run died when the disk filled again
  (rc 101). I deleted `target/grid-base` and `target/debug/incremental` and
  reran: ok. Lib 1356 passed; `all` 4202 passed, 73 ignored. This includes the
  glued grid against the regenerated base.

## Mutations

Each mutation was applied by `sed` and reverted from a copy. Afterwards
`git status` was clean. Each ran `cargo test -p borzoi-cst --lib --
parser::tests::patterns` and `cargo test -p borzoi-cst --test all --
parser_diff_glued_brack_pat_grid:: parser_diff_accessor_rules::`. The filters
go after `--` this time: round 1's report noted that its integration runs for
A, C and D printed nothing because cargo refused two filters.

| mutation | caught by |
|---|---|
| A: members take the glued list (`HighPrecedenceBrackApp => true` in `is_adjacent_app_marker`, i.e. round 1's plain port) | `parser_diff_glued_brack_pat_grid::glued_brack_pattern_recovery_is_mains` (members lose declarations `main` keeps; checked against the base) |
| B: no glued list is an argument anywhere (`=> false`, i.e. `main`) | `patterns::glued_list_arg_after_head_name_parses_as_spaced`, `patterns::glued_list_arg_grid_matches_spaced_form`, `glued_brack_pattern_grid`, `glued_brack_pattern_recovery_is_mains` (the manifest records the improvements) |
| C: FS0584 at the marker, not the argument before, in the pattern sweep | `patterns::glued_list_arg_grid_matches_spaced_form` only: the grids compare verdict and tree, not this span |
| D: lambdas do not take the glued list (`parse_fun_expr` skips `skip_glued_list_marker`) | `patterns::glued_list_arg_grid_matches_spaced_form`, `glued_brack_pattern_grid` (the `fun x@` row) |

## Not checked

- `tools/ci/project-corpus-gate.sh` (the corpus-diff job), `cargo test -p
  borzoi` (lsp) and the lsp sweeps. The change is in cst's parser; CI runs these.
- On the final base `7ba24c3`:
  - the sema tests and the cst and sema sweeps were not rerun. They last ran,
    all ok, on `5a99959`. Since then #2204 changed cst's digit-separator lexing,
    which this change does not touch.
  - The docs were last built on `73edd2c`.
- macOS.
- The codex review.

## Notes for reviewers

- **Stale bases.** `tools/cst-grid-base.sh` on this Linux container rewrites 8
  other bases, much smaller each time:
  - `bracket_leftovers_grid`;
  - `debris_grid`;
  - `decl_sequence_grid`;
  - `module_recover_grid`;
  - `nested_module_scope`;
  - `rhs_error_grid`;
  - `unfinished_followers`;
  - `brace_field_equals_grid`.

  `brace_field_equals_grid` shrinks although its base was committed in the same
  merge as its grid. So this may be a Linux-vs-macOS difference in the script
  rather than staleness; I did not establish which. I reverted them all.
- **Pitfall.** Never share a `CARGO_TARGET_DIR` between worktrees. Cargo can
  silently test the wrong parser.
- **Members** still read a glued list as an error, as on `main`.
  `static member F[…] = …` in RelaxWhitespace2 and the review's
  `member this.M[b] x = 1` are FCS-accepted sources we reject. They become
  reachable once #2137 lands.
- **Disk.** This container's disk filled twice: `target/debug/incremental` and
  the base script's `target/grid-base` together exceed 30 GB. I deleted them
  between runs. Each run that hit the full disk was rerun and is reported by its
  rerun.
