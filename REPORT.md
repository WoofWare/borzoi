# Report: 2d, FsYacc's engine and which actions report (#2)

**Branch:** `claude/fsyacc-engine-2d`, one commit `3241f979` on `claude/fsyacc-terminals-2c`
(`08830f12`, 2c round 3). It was the overnight engine commit, with the fixes below and the
message rewritten so it reads without the overnight plan. It had said "Stage A4", "A3" and
"C2".

## What's in it

- **Product: nothing.** `parser::fsyacc::engine` and the generated `parser::fsyacc::verdict`
  are behind a new test-only feature, `fsyacc-engine` (on top of `fsyacc-terminals`), which the
  crate's self dev-dependency turns on.
- **Tests:**
  - the `fsyacc_engine` group;
  - `common/pars_fsy.rs`, the pars.fsy reader moved out of `fsyacc_tables.rs`, which now
    keeps each action's text;
  - the ignored `parser_corpus::fsyacc_engine_accepts_what_both_parsers_accept` and
    `parser_corpus_diff::fsyacc_engine_over_the_corpus`;
  - the recovery grids' cell generators made shared (`parser_diff_recovery.rs`,
    `parser_diff_operandless_yield_grid.rs`, `parser_diff_unclosed_begin_grid.rs`: refactors
    only);
  - `fsyacc_corpus.txt` and `fsyacc_grids.txt`.

## Review finding 4: helpers marked `may_raise` that only report

**Shown first:** against the old `verdict.rs`, the new test `an_ordinary_do_is_certain`
failed: `do ()` ran `uncertain_from: Some(44)` (from `mkSynDoBinding`'s reduction). So did
`verdicts_are_pars_fsy_s`, once REPORTERS was reclassified, because the table no longer
matched.

**Classification, read again at the corpus pin:**
- Only `RecoverableParseError` starts recovery; prim-parsing.fs's `interpret` catches nothing
  else.
- In ParseHelpers.fs only `raiseParseErrorAt` (line 288) raises it. Its callers are
  `mkSynMemberDefnGetSet` (lines 376–571), `idOfPat` (986) and
  `checkForMultipleAugmentations` (990).
- Line 270 is the inline-IL parser *catching* it.
- No other file in the compiler raises it, apart from prim-parsing.fs (the engine) and
  CompilerDiagnostics.fs.

So:
- **may raise:** `raiseParseErrorAt`, `idOfPat`, `checkForMultipleAugmentations`,
  `mkSynMemberDefnGetSet`;
- **only report:** `mkSynDoBinding`, `mkSynUnionCase`, `mkAbstractMember`,
  `mkClassMemberLocalBindings`, `ParseAssemblyCodeInstructions`, `ParseAssemblyCodeType`.

**Regenerated `verdict.rs`:** 15 productions go from may-raise to not:
- `classDefnMember` ×6;
- `attrUnionCaseDecl` ×5;
- `doBinding`, `hardwhiteDoBinding`;
- the `(# … #)` type representation;
- `inlineAssemblyExpr`.

Of 373 reporting productions:
- 167 always report (2 raise);
- 48 report unless a child is an error (1 may raise);
- 158 depend on values (23 may raise, before 38).

**What moved** (each line checked with spans stripped, to separate it from 2c's span change):
- `fsyacc_corpus.txt`: 8 files go from `may-raise(true)` to `may-raise(false)`. They're the 7
  `E_accessibilityOnInterface*` files and `Member/Interface 06.fs`, all through
  `classDefnMember`. `du_with01.fs` leaves the file, because 2c now pins it as a terminal-stream
  divergence (a span), and the engine grades only equal streams. Now: 106 files FCS rejects that
  the engine doesn't (39 of them reduce a may-raise production), plus 2 with no FCS verdict.
- `fsyacc_grids.txt`: no line moves except that its 128 terminal pins gain spans (2c's
  format). All 128 are `ours MODULE_COMING_SOON fcs OBLOCKEND_COMING_SOON`.

**Not checked:** what 2e's 1% gate reads after this reclassification is for 2e's report.

## Review finding 3: the corpus gradings read a manifest another test rewrites

`corpus_terminal_divergences()` in `parser_corpus_diff.rs` computes the set of files whose
terminal streams differ once per test process (a `OnceLock`). The terminal grading, the engine
grading (and 2e's units grading) all use it. None reads `fsyacc_terminals_corpus.txt`.
`parser_corpus.rs`'s engine test still reads the checked-in `parser_corpus_diff.txt` and
`fsyacc_terminals_corpus.txt`. It runs in a different step (`parser-corpus`), which doesn't
rewrite them.

## Review finding 1 (carried): symbols

`run(source, symbols)` and every engine grading take the file kind's symbols
(`fcs_parse_symbols`).

## Rebase onto 2c (rounds 2 and 3)

- **Conflicts:**
  - `common/mod.rs`: 2c's `fcs_parse_verdict` and 2d's `fcs_error_numbers`, both kept;
  - `parser_corpus_diff.rs`: the terminal grading now reads the shared set and 2c's
    `fcs-error`-aware verdict;
  - `fsyacc/mod.rs`: the gates.
- **Gates:**
  - the engine group and the two engine corpus tests → `fsyacc-engine`;
  - the shared divergence set → `fsyacc-terminals`.
- **After the rebase onto round 2, and again onto round 3 (which applied cleanly):**
  `fsyacc_` tests (15) and the engine corpus gradings pass with no manifest moving.

## Mutation

Inverting the recover-child guard (`!=` → `==` on `Kind::Recovered(true)`) fails
`engine_over_the_recovery_grids`. Reverted.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `3241f979`:
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1350 unit and 4184 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok. `parser-corpus` and
  `parser-corpus-diff` include the engine gradings.
- `bash tools/cst-grid-base.sh 08830f12` (2c, which has `fsyacc-terminals` but no engine): exit
  0, all 7 base files written. I reverted them; they differ only by `main`'s movement. The first
  try failed because the disk filled up; I freed space and reran.
- No product code changes, so I didn't run sema's or lsp's suites.
