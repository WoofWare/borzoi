# Report: #1419 (unclosed-`begin` key), round 2

**Commit:** `dcb897bd328e9ef090f8806d7be6cbeaff9a9c15` on `claude/unclosed-begin-key-1419`, one commit on top of `origin/main`
at `0a2ebf7c`. It starts from the coordinator's rebased copy `1ab8e945` (reviewed as
`refs/reviews/claude/unclosed-begin-key-1419/1`) and replaces it. Every check below passed.

## The three findings

1. **`begin (* comment *) begin x`** (whitespace-only adjacency): adjacency now goes by
   the next *significant* token (`range_audit::first_significant_token_from`), so a block or
   line comment between a `begin` and what follows is trivia. Such a run of nested `begin`s is
   now outside the claim (item 3), so it grades as `main` does.
   `each_condition_of_the_begin_key_holds` covers `begin (* comment *) x`,
   `begin // comment⏎  x` (both claimed) and `begin (* comment *) begin x` (not claimed).
   The generated check puts a space, a block comment and a line comment in every gap.
2. **`#line`-mapped locations taken by text**: a mapped FS0553 location now counts only where
   a real `BEGIN` token starts, in our parse's tokens; comments are trivia there. Covered:
   - the review's `    begin⏎# 1 "a.fs"⏎ // begin⏎       x⏎` (claims the real `begin` at 4);
   - `// comment⏎# 1 "a.fs"⏎    begin x⏎`. Here the mapped place inside the comment comes
     *before* the real `begin`, which is the next significant token after it. Without the
     check that place claimed the declaration first. This case was needed: the first
     version of the test didn't catch removing the check.
3. **`begin match begin x` / `match begin x`**: narrowed as you asked. FCS's key moves only
   where all of these hold:
   - FCS reports 553 at a real `BEGIN` token;
   - the next significant token after it is where FCS starts an `Expr` declaration;
   - that declaration's expression is `FromParseError` and holds no other
     `FromParseError` (of an expression, pattern or type).

   Everywhere else nothing moves, and the relation grades exactly as `main` does. To make
   "as `main` does" exact, `main`'s reconciliation is restored unchanged:
   `range_audit::unclosed_begin_body_start`, `impl_decl_unclosed_begin` and
   `Unit::unclosed_begin`, which key ours at the body for the bodies `main` claims. Where the
   new rule claims a `begin`, it moves FCS's key to the `begin` and puts ours back at the
   `begin` too (our unit whose `unclosed_begin` is that `begin`).

**Why a claimed key can't hide a real divergence.** The `begin`'s body is exactly the
tokens after it, so the only declaration that can start at its first token is the one the
`begin`'s `recover` reduction made. Every other declaration starts before the `begin` or
after its body. The single-`FromParseError` condition rules out the declaration being
another recovery's. And which `begin` is claimed is decided from FCS's record and the
file's tokens, never from our tree.
`a_declaration_moved_off_its_begin_is_reported` checks the other direction: 832 claimed
declarations of ours, moved to where FCS ranges them, are each reported.

**Checking that unclaimed cells grade as on `main`.** `check_begin_key` grades each cell
twice: as now, and with `grade_units(…, key_begins: false)`. The second is `main`'s grading
line for line: the diff of `recovery.rs`/`range_audit.rs` against `main` removes only a doc
line, a filter moved into `fcs_diagnostic_spans` unchanged, and two lines of `grade` that
moved into `grade_units`. Where no `begin` is claimed, both verdicts, offenders included,
must be identical. Where one is claimed, no unit from that `begin` on may be reported.
- `a_cut_short_keyword_changes_only_what_the_key_claims` (your generated check): `match`,
  `if`, `while`, `try`, `fun`, `lazy`, `do` and `not` (or none) before, between and after one
  or two unclosed `begin`s around a name, with a space, a block comment or a line comment in
  each gap. That's 2430 cells: 21 are claimed, and the other 2409 grade identically to `main`.
- `an_earlier_error_does_not_split_an_unclosed_begin`: the grid's 128 bodies after each of
  9 earlier errors, now including the unclosed `(` that round 1 left out: 1152 cells, 805
  claimed, and the other 347 identical to `main`.

## Not covered (graded as on `main`; any false divergence there is loud)

- Nested unclosed `begin`s (`begin begin x`, `begin (begin x`), and any `begin` whose
  declaration holds another recovery (`begin match begin x`, `begin fun`, a cut-short `if` or
  `match` around it, an unclosed bracket inside the body).
- A body FCS ranges from somewhere other than the token after the `begin`: an unfinished
  `function` from its error token, `?x..y` from the `?`.
- An unclosed `begin` that is an operand of a larger module-level expression, where the root
  isn't `FromParseError`.

For all of these, `main`'s body-start rule still applies (names, `yield`, `return`, `lazy`,
nested `begin`s down to such a body). Otherwise the two keys differ and the relation
reports a divergence that isn't real. The engine can settle these later.

## Mutations (each tried, then reverted)

Groups: `parser_diff_unclosed_begin_grid::`, `common::recovery::`,
`parser_diff_recovery::` (67 tests). The unmutated baseline passes.

| mutation | caught by |
|---|---|
| R0 no move of FCS's key | 8 tests, incl. `debris_grid`, the cut-short and earlier-error checks |
| R1 no real-`BEGIN`-token check | `each_condition_of_the_begin_key_holds` (after adding the comment-before-`begin` case; it survived the first version) |
| R2 root `FromParseError` only, not single | `each_condition…`, the cut-short and earlier-error checks, the grid key check |
| R3 any `Expr`, no `FromParseError` check | same four |
| R4 ours not moved back to the `begin` | 7 tests, incl. `diff_unclosed_begin_grid` and `debris_grid` |

## Manifest movement

`debris_grid.txt` loses the same 5 lines as in round 1 (`-> foo ;; begin`, `_ foo ; begin`,
`_ foo ;; begin`, `private foo ; begin`, `private foo ;; begin`, each `| divergent`). They
are claimed by the narrowed rule: the `begin` ends a line, and its body is the next line's
`let after = a`, a single recovery. No other manifest moves.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

- `cargo fmt --check`: ok
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`: ok
- `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items`: ok
- `cargo test -p borzoi-cst`: ok (1343 unit; 4148 integration passed, 69 ignored)
- `bash tools/ci/corpus-sweeps.sh cst` (outside the devshell, under setpriv): ok, all 13 steps
- The mutation runs above, and two runs of the new tests with a temporary print for the
  counts (805 of 1152, 21 of 2430, 832 moved).

## Not checked

- `sema`/`lsp` and the project-corpus gate: test code in `borzoi-cst` only.
- macOS.
- Codex.
