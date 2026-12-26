# Report: 2d, FsYacc's engine over FCS's own terminals (#2)

**Branch:** `claude/fsyacc-engine-2d`, one commit `f0f2bdb3` on `36599874` (2cr round 3).

The engine now runs on FCS's own terminals, as you asked after the design review. Nothing calls
the adaptor, which isn't on this branch.

## What changed from the 2d you reviewed

- **Product: still nothing.** `parser::fsyacc::engine` and `verdict` are behind
  `fsyacc-engine`, which now sits on `fsyacc-reference` (there's no `fsyacc-terminals`). The
  engine module is unchanged: it always took terminal tags (`run(&[u16], start_state)`).
- **Tests:**
  - `fsyacc_engine::run(path, source)` reads FCS's terminals for that file
    (`common::fcs_terminals_at`, under `fcs_parse_symbols(path)`, at the default language
    version) and passes their **tags** to the engine;
  - `run_source` writes a hand-written source to a `.fs` file first, and
    `grade(path, source, fcs_json)` takes the path.
- **New, as you asked: `a_conditional_error_is_read_under_the_files_symbols`.**
  `#if INTERACTIVE⏎let x = )⏎#endif⏎` and the same under `COMPILED`, each as `.fs` and `.fsx`.
  The engine rejects exactly the two cells `ast-batch` rejects. That's the `.fsx` file under
  `INTERACTIVE` and the `.fs` file under `COMPILED`.
- **Gone:**
  - `parser_corpus::fsyacc_engine_accepts_what_both_parsers_accept`: it ran the engine on our
    stream with no .NET, and nothing else needs it;
  - `corpus_terminal_divergences` and the terminal grading;
  - `common::fcs_parse_verdict`, now unused.
- **The older-version panic:** 2d runs no corpus or grid at an older version. Every run is at
  `LanguageVersion::DEFAULT`, so nothing reaches `fcs_terminals_at`'s legacy panic, and there's
  nothing to skip.

## The 81 files and 494 cells come in

**Grids** (`engine_over_the_recovery_grids`: the operand-less-yield, unclosed-begin and
bracket-leftover cells, every one now): no false rejection, and **no cell FCS rejects that the
engine doesn't**. `fsyacc_grids.txt` goes from 128 pins, all of them terminal-stream
differences, to **0**.

**Corpus** (`fsyacc_engine_over_the_corpus`, every implementation file): no false rejection,
asserted. **`fsyacc_corpus.txt` grows rather than shrinks: 108 → 141 lines.**
- No line is removed.
- The 33 added are files that were left out before because their streams differed (for example
  `du_with01.fs`, `Id 02.fs`–`Id 07.fs`, `Unfinished escaped ident 01/02.fs`, the
  `E_BeginWithUppercase04.fsx` pair). FCS rejects them, and the engine passes a value-dependent
  action and makes no claim.
- Now: 139 files FCS rejects that the engine doesn't (61 of them through an action that may
  raise), and 2 with no FCS verdict.

So the grid pins vanish, and the corpus records 33 more "no claim" files. That's the honest size
of what the engine doesn't decide, rather than files hidden behind a stream difference.

## Still as you reviewed

- The `may_raise` reclassification (REPORTERS) and the regenerated `verdict.rs`: 373 reporting
  productions. 167 always report (2 raise), 48 unless a child is an error (1 may raise), and
  158 depend on values (23 may raise).
- `an_ordinary_do_is_certain`, `four_inputs` (its `)`-error check now reads the names from FCS's
  terminals), `every_reporter_is_called`, `a_deprecated_operator_name_is_value_dependent`.
- **Mutation:** inverting the recover-child guard fails `engine_over_the_recovery_grids` (run on the
  previous base, 20d64a9c; not rerun on 36599874).

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (the whole suite)             ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 36599874                                       ok (8 bases written, reverted)
```
