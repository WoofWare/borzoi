# Report: 2c round 2, the terminal stream FCS's parser reads (#2)

**Branch:** `claude/fsyacc-terminals-2c`, one commit `63c99f0f` on `4c371a87` (2b2). Started from
round 1's head `fe630d65`; its two credit lines are kept.

## The five findings, each shown first

All the adaptor fixes are test-only (`parser::fsyacc::terminals`). The new test
`neighbours_and_forms_read_as_fcs_reads_them` holds 10 sources to FCS. Before the fixes, all 10
failed:

| Source | Before (ours / FCS) |
|---|---|
| `let x = (\|) null` | `BAR_JUST_BEFORE_NULL` / `BAR` |
| `let f = function \|⏎  null -> 2` | `BAR` / `BAR_JUST_BEFORE_NULL` |
| `$"abc"B`, `$"a{x}"B`, `$"""abc"""B`, `$@"abc"B` | `INTERP_STRING_BEGIN_END`/`_END` / `BYTEARRAY` |
| `let x = -(*`, `let x = -"` | `ADJACENT_PREFIX_OP` / `MINUS` |
| BOM + `let x = 1`, no final line break | block end `0..12` / `3..12` |
| `let x = "a␍b"`, no final line break | block end `11..13` / `0..13` |

1. **P2, the grid-base build.** The adaptor and every test that needs it are now behind a new
   test-only feature, `fsyacc-terminals = ["fsyacc-reference"]`, which arrives with the adaptor
   and which the crate's self dev-dependency turns on. Before: the reviewer's compile failure
   against `4c371a87` (`fsyacc-reference` without the adaptor). After: `bash
   tools/cst-grid-base.sh 4c371a87` exits 0 and writes all 7 base files. I reverted those base
   files, not committed them: they differ only because `main` has moved since its bases were
   made, as in 2a. `crates/cst/AGENTS.md` mentions the feature.
2. **P2, `|` before `null`:** the lookahead is the next significant **raw** token (the next
   token FCS's lexer reads), not the next filtered one.
3. **P2, byte interpolations:** each `*BytesBeginEnd` form, and `InterpEndBytes`, map to
   `BYTEARRAY`.
4. **P3, unterminated neighbour:** adjacency is false when the next raw token is an
   unterminated string or comment.
5. **P3, end-of-file spans:** only LF starts a line, and the first line starts after a BOM.

## The pair grid (the coordinator's request)

`tests/all/fsyacc_terminal_pairs_grid.rs`:

**Samples:** 210 `SAMPLES`:
- every keyword, bracket and punctuation token;
- each literal suffix that names a different terminal (`1y`…`1un`, `0x1uy`, `0x1lf`, `1I`,
  `1m`, `1.0f`, `1..`, `1a`, `'a'B`, `"a"B` …);
- an operator of each class lex.fsl names, plus the ones the lex filter rewrites beside a
  neighbour (`-`, `+`, `-.`, `+.`, `%`, `%%`, `&`, `&&`), and glued and long forms
  (`$!`, `?>=`, `.+`, `<<<`, `>>>`);
- every interpolated string's parts, with and without a byte suffix, the triple, verbatim and
  extended forms included;
- comments, the unterminated string, triple, verbatim and interpolated strings and comment, and
  an unknown character.

`every_token_kind_has_a_sample` checks that together the samples lex to every `TokenKind` and
to each of the three error kinds.

**Cells:** every ordered pair, with `""`, `" "`, `"\n"` or `")"` between, in `let x = …⏎`:
176,400 cells.

**Cost:** about 40 s for the whole grid on this 4-core machine, one FCS request per cell. So I
didn't batch cells into shared sources, which can't be isolated in general: an unterminated
token or an open bracket reaches the rest of the file.

**Where it runs:**
- The whole grid (`every_pair_reads_as_fcs_reads_it`, ignored) is in the
  **`decl-sequence-streams`** sweep step. CI's workflow names the steps itself, and I may not
  edit `.github/workflows`, so a new step wouldn't run in CI. The step now passes two filters
  (`ignored_filters`), and its comment says ~12 min.
- A covering set (each sample on each side of each separator, 840 cells) runs in the ordinary
  suite against the same manifest (`a_covering_set_of_pairs_reads_as_fcs_reads_it`).

**Rule:** exact on names and spans. A differing cell is pinned in `fsyacc_terminal_pairs.txt`
(10,856 cells) and must be explained by the lex filter, as in the declaration grid. Its
lex-filter stream parts no later, unless the terminal is a `*_COMING_SOON`/`*_IS_HERE` copy.

**Result:** no cell is unexplained, so with this round's four adaptor fixes the grid finds
nothing further. The pins by first difference:

| First difference | Cells |
|---|---|
| `OBLOCKBEGIN` span | 4,764 |
| `OBLOCKSEP` span | 1,949 |
| `TYPE_COMING_SOON`/`MODULE_COMING_SOON` against FCS's block end (the unwind) | 1,192 each |
| `OBLOCKEND_COMING_SOON` span | 905 |
| `OBLOCKSEP` against `GREATER_RBRACK` | 190 |
| `OLET`/`LET` | 122 |
| `OBINDER`/`BINDER` | 122 |

The rest are small. All of these are lex-filter differences.

**Would it have found this round's bugs?** Yes. I undid each fix and reran the whole grid:

| Fix undone | Manifest | Unexplained (generated from scratch) |
|---|---|---|
| `null` lookahead | 2 lines move | 1 cell, `let x = \|)null` |
| Byte interpolations | 3,164 lines move | not run |
| Unterminated neighbour | 24 lines move | 24 cells, e.g. `let x = &&"a` |
| End-of-file lines | nothing moves | — |

Every cell ends with a line break, so the grid can't see finding 5; the new test holds it.

**Change to the lex-filter comparison** (common's `filtered_streams_at`, test-only): it
panicked on a lex error in our stream. It now reads one as FCS does:
- nothing for an unterminated string or comment, where FCS's lexer ends the file;
- a name of no FCS token for an unknown character, so the streams part there.

Without this, 5,207 cells were "unexplained" only because the comparison refused them. The 230
lex-filter tests, `decl-sequence-streams`, and the corpus grading are unchanged by it.

**Hostile table:** the new grid has a row in `boundaries.tsv`. I first wrote it `pending 3`,
as the declaration grid has, and the harness's own test refused it: a new generator may not add
to the pending backlog (235 against 234). It is now `not-applicable`, with the reason the lexer
grids give: a closed domain swept whole, one line, where hostile text around the line changes no
pair.

## Manifests

| Manifest | Change |
|---|---|
| `fsyacc_terminals.txt`, `fsyacc_terminals_grid.txt`, `fsyacc_terminals_corpus.txt` | None from this round's fixes (81 corpus pins, 10 FCS-accepted) |
| `fsyacc_terminal_pairs.txt` | New, 10,856 lines |

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `b5b1a23b`, which differs from `63c99f0f` only in that `boundaries.tsv` row:
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1350 unit and 4178 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok. `decl-sequence-streams` now runs 3
  tests, the whole pair grid among them.
- `borzoi-sema`'s `fcs_dump_unresolved_sdk::` (4 tests) and `borzoi`'s `fcs_bridge::`
  (3 tests): ok.
- `cargo test -p borzoi-oracle-harness`: 1 failure, the pending row above.

On `63c99f0f`: `cargo test -p borzoi-oracle-harness` passes (257 + 7).
