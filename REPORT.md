# Report: 2cr, the terminals FCS's own lex filter returns (#2)

**Branch:** `claude/fsyacc-oracle-terminals-2cr`, one commit `20d64a9c` on `main` at `51e82264`.

**This restarts `claude/fsyacc-terminals-2c` after five review rounds**, as you asked. 2c's last
head, `2c05c792` (`96a3f1dd` rebased), is left where it is.

## First: the independent review's claim, checked

The claim: "taking the `ADJACENT_PREFIX_OP` rewrite out altogether would leave the random search
green". **It's right.** On `96a3f1dd`, I made `is_adjacent_prefix` never taken (`if false &&
is_adjacent_prefix(...)`) and ran:

| Check | Result |
|---|---|
| Random search, 180 s, seed 4242 | 480,000 cases, 2,198 declined, **0 unexplained** |
| Pair grid, regenerated | **0 unexplained**; only its exact manifest moves, 15,943 → 25,775 pins |
| `fsyacc_terminals::` group | all 7 pass |

So the explanation rule couldn't see a missing rewrite at a sign, because FCS's lex-filter stream
already holds the rewritten token and ours doesn't. Only the exact manifests would have caught
it.

## What's in it

- **Product: nothing.** Test code and the test-only `fcs-dump` only.
- **`fcs-dump tokens-lexfilter-internal-batch`:**
  - takes `<path>\t<lang>\tterminals` and `<path>\t<lang>\tterminals\t<symbols>`; the symbols
    form is matched first, so a symbol may be called `terminals` (your fix);
  - returns each token FCS's lex filter hands its parser: name (`token_to_string`), **tag**
    (`tagOfToken`, new) and range, copies included;
  - the plain request is unchanged, apart from a `Tag` of -1 on each token.
- **`common::fcs_terminals_at`** returns `FcsTerminal { name, tag, span }`.
  **`common::fcs_parse_symbols`** gives `COMPILED`+`EDITING` for `.fs`/`.fsi` and
  `INTERACTIVE`+`EDITING` for `.fsx`.
- **Left out**, as you said: `terminals.rs`, the `fsyacc-terminals` feature, the `sign_fold`
  split, the pair grid, the search, the explanation code, and the four terminal manifests.

## Tests (group `fsyacc_oracle_terminals`, under `fsyacc-reference`)

- `names_are_the_tables_terminals`: over every lex-filter fixture as a `.fs` file:
  - each terminal's name is `TERMINALS[tag]`;
  - the stream ends in exactly one `EOF`;
  - each `*_COMING_SOON` comes six to a run before its `*_IS_HERE`, and each `*_IS_HERE`
    has six before it.
- `terminals_are_read_under_the_files_symbols`: `#if INTERACTIVE⏎let x = )⏎#endif⏎` and the
  same under `COMPILED`, each as `.fs` and `.fsx`:
  - where the symbol is the file kind's, the stream starts
    `OLET IDENT EQUALS OBLOCKBEGIN RPAREN_COMING_SOON×6 RPAREN_IS_HERE`, and `ast-batch` reports
    an error;
  - elsewhere it's `EOF` alone, and `ast-batch` reports none.

**Mutations:**
- Sending FCS no symbols fails the second test (`#if INTERACTIVE` as `.fsx` reads `["EOF"]`).
- Reading the tag one off fails both.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

- `cargo fmt --check`; workspace clippy; featureless `cargo clippy -p borzoi-cst --lib`; both
  `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1351 unit and 4190 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 14 steps ok.
- `fcs-dump` changes, so: `borzoi-sema`'s `fcs_dump_unresolved_sdk::` (4) and `borzoi`'s
  `fcs_bridge::` (3): ok. The first `fcs_bridge` run failed to compile because the disk filled
  up; I freed space and reran it.
- `bash tools/cst-grid-base.sh origin/main`: exit 0, 8 bases written (reverted: `main` has moved
  since they were made).

## Next

2d on top: `run` takes FCS's terminals (by tag) and never calls the adaptor. That's the next
push.
