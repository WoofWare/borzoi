# Report: 2c, the terminal stream FCS's parser reads (#2)

**Branch:** `claude/fsyacc-terminals-2c`, one commit `e0cbb5cc` on
`claude/dropped-tokens-recorded-2b2` (`4c371a87`, the head of its review record
`refs/reviews/claude/dropped-tokens-recorded-2b2/1`), on `main` at `a6b183fc`, where 2a has
landed. It was the overnight change's terminal-stream part, with the fixes below and the
message rewritten.

## What's in it

- **Product:** two `sign_fold` functions are now `pub(super)`, so the adaptor can share them.
  Nothing else in the product changes.
- **Test-only (`fsyacc-reference`):** `parser::fsyacc::terminals`, the adaptor from our
  filtered stream to FsYacc's terminals. It reads the dropped tokens from
  `filter_collect_swallowed` (`terminals_of(raw, run, swallowed, lang)`), not from `FilterRun`.
- **Tests:**
  - the `fsyacc_terminals` group (4 tests);
  - the ignored grid `every_declaration_pair_streams_fcs_terminals` and
    `fsyacc_terminals_over_the_corpus`;
  - `common::{fcs_parse_symbols, fcs_terminals_at, terminal_divergence[_at],
    fcs_parse_verdict}`;
  - three manifests;
  - in `tools/fcs-dump`, a `terminals` request in `tokens-lexfilter-internal-batch`, which
    carries the symbols.

## 1. Terminal streams under the conditional-compilation symbols (review finding 1)

**Shown first:** FlagCheck.fsx's text reads as `EOF` alone under no symbols. Under a script's
symbols it reads as `IDENT STRING EOF`, the program `ast-batch` grades. The overnight code read
both sides under no symbols.

**Fix:**
- `common::fcs_parse_symbols(path)`: `COMPILED`+`EDITING` for `.fs`/`.fsi`, and
  `INTERACTIVE`+`EDITING` for a script, as FCS's `ParseFile` defines them.
- Our adaptor gets them through `terminals(source, symbols, lang)`, and FCS's side in the
  request line.
- The fixtures, the grid and the corpus all use them, with per-file symbols in the corpus.

**Held by:** `a_script_is_read_under_a_scripts_symbols`. Mutation: with no symbols for FCS's
side, it fails with `terminal@0 ours IDENT fcs EOF`. I first wrote its expected stream as
`IDENT STRING ODECLEND EOF`, which was a guess and wrong; FCS agrees with ours.

## 2. What 2b left out: every dropped token's place, by span (coordinator, round 2)

**Change:** `terminal_divergence_at` compares the full streams, `*_COMING_SOON` and
`*_IS_HERE` copies included, by name **and span**. A pin is the first difference:
`terminal@<i> ours <name> <span> fcs <name> <span>`. The overnight version compared names only.

**What that showed first:** with spans, the corpus pins went from 59 to 769 files. 660 of the
new ones were block ends at the end of a file **without a final line break**:
- Ours writes such a block end empty at the end, e.g. `18661..18661`.
- FCS spans the file's last line, `18635..18661` in `buildtools/fslex/Lexing.fs`.
- With a final line break, the last line is empty and the two agree. That's why no fixture
  showed it.
- FCS's `EOF` itself is empty at the end. My first attempt gave `EOF` the last line too, and
  843 files then differed at `EOF`, which showed me that.

**Fix in the adaptor** (test-only; the lex filter's product stream is unchanged): every terminal
our filter writes empty at the end of the file takes the last line's span, and `EOF` stays
empty. `the_blocks_closed_at_the_end_span_the_last_line` holds it against FCS, with and without
a final line break. Without the rule it fails with
`terminal@5 ours OBLOCKEND_COMING_SOON 13..13 fcs OBLOCKEND_COMING_SOON 8..13`.

**Manifests now** (all three regenerated, and passing unchanged on the final base):

| Manifest | Lines | What moved |
|---|---|---|
| `fsyacc_terminals.txt` | 2 | The two `#light` lines, now with spans |
| `fsyacc_terminals_grid.txt` | 494 (69 `fcs-accepts`) | Same cells at the same index and names as before; every line only gains its spans |
| `fsyacc_terminals_corpus.txt` | 81 (10 `fcs-accepts`, 71 `fcs-rejects`) | The 59 old files, at the same index and names, with spans; and 22 new ones that part only at a span |

All 22 new corpus files part at a virtual token whose span our lex filter writes differently
from FCS's:
- a block separator, e.g. `Do 03.fs`: `ours OBLOCKSEP 23..31 fcs OBLOCKSEP 30..31`;
- a block end, e.g. `ilwrite.fs`: `ours OBLOCKEND_COMING_SOON 77826..77827 fcs … 77826..77830`;
- a block begin, e.g. `du_with01.fs`.

Their first differences by kind (counted over all 81):

| First difference | Files |
|---|---|
| `ours MODULE_COMING_SOON fcs OBLOCKEND_COMING_SOON` (rejects) | 18 |
| `ours TYPE_COMING_SOON fcs OBLOCKEND_COMING_SOON` (rejects) | 14 |
| `OBLOCKSEP` span (rejects) | 14 |
| `ours LEX_FAILURE fcs IDENT` (rejects) | 12 |
| `OBLOCKEND_COMING_SOON` span (accepts) | 6 |

The first two rows are the expression-context unwind before a `module`/`type` that FCS makes
and ours doesn't.

**Also fixed:** a newly pinned file can be one `ast-batch` can't parse at all (it answers with
an `Error` record). The verdict is read with a typed `fcs_parse_verdict`, which returns `None`
there and pins `fcs-error`. None is pinned now. A `serde_json::Value` parse of the whole record
hit the recursion limit on deep files, so the parse is typed.

## 3. A sentence I took out of the message

The message I first pushed (`e3613163`) said that the corpus's differing files are
"computed once per test process (`corpus_terminal_divergences`)". That memo arrives in 2d,
which is where review finding 3 put it; 2c doesn't have it. I removed the sentence and pushed
`e0cbb5cc`, with the tree unchanged.

## 4. Two defects of mine, found by the first gate on this branch (fixed)

- `cargo fmt` hadn't been run after my edits.
- The `terminals.rs` unit test still called `terminals(source, lang)` with two arguments.

## Figures in the message, checked

- 241 lex-filter fixtures (counted with a temporary `eprintln!`, not committed), plus the 2
  `#light` sources: the only lines in `fsyacc_terminals.txt`.
- 494/69, and 81/10 with the 59/22 split: counted from the manifests above.
- The adaptor's names (`$!` → INFIX_COMPARE_OP, YIELD, UINT8, LEX_FAILURE,
  BAR_JUST_BEFORE_NULL): read in `terminals.rs`.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `e3613163`, whose tree `e0cbb5cc` keeps (only the message changed):
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1350 unit and 4175 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok, including `decl-sequence-streams`
  (2 tests) and `parser-corpus-diff` (3 tests, the terminal corpus grading among them).
- `fcs-dump` changes, so: `borzoi-sema`'s `fcs_dump_unresolved_sdk::` (4 tests, the mode
  table) and `borzoi`'s `fcs_bridge::` (3 tests): ok. I didn't run the whole sema/lsp suites;
  2c changes no product code they use.

## Not checked

- Only the default language version is graded.
- The 22 span-only pins are lex-filter span differences, which this branch pins but doesn't
  change.
