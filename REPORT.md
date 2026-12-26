# Report: 2c round 3, the terminal stream FCS's parser reads (#2)

**Branch:** `claude/fsyacc-terminals-2c`, one commit `08830f12` on `main` at `55629dd6`, where 2b2
has landed (#2161). Started from round 2's head `f402c1a3`; its two credit lines are kept.

## Widened grid first

Three families, each for a context a terminal depends on, added to
`fsyacc_terminal_pairs_grid.rs`:

- **An operand glued after a sign or prefix operator second:** every first sample, every
  separator, a second from `OPERATOR_SAMPLES` (16: `-`, `+`, `-.`, `+.`, `%`, `%%`, `&`, `&&`,
  `!`, `~~~`, `!!`, `?`, `$`, `$!`, `?>=`, `.+`), then `1` or `y`.
- **No final line break:** every pair with a space between.
- **After a type application:** every sample glued after `f<int>` or `f<List<int>>` and before
  `1` or `y`. Also every operator text of one or two of lex.fsl's operator characters
  (`!$%&*+-./<=>?@^|~`, 306 texts) the same way, which reaches every split of an operator that
  starts with `>`. I added that last part because the samples alone don't reach the review's
  `>?+`.

**Size:** 249,072 cells (after removing duplicates), about a minute for the whole grid. The
covering set in the ordinary suite takes each family too: 2,309 cells.

**On round 2's head, before any fix,** the widened grid left **1,278 cells unexplained**:
- 1,234 at the end of the file (`let x = ! class`: ours `OBLOCKBEGIN 0..15`, FCS `10..15`;
  `let x = ! do`: ours `OBLOCKBEGIN 0..12`, FCS `ODECLEND 0..12`);
- 34 signs after `@>|}`/`@@>|}` (`ADJACENT_PREFIX_OP` or a folded `INT32` against FCS's
  `MINUS`, `PLUS_MINUS_OP`, `PERCENT_OP`, `AMP`, `AMP_AMP`);
- 8 + 4 `f<List<int>>$@…` (ours `INFIX_AT_HAT_OP`, FCS `INFIX_COMPARE_OP`).

## The three fixes (test-only, in the adaptor)

1. **Sign adjacency and folding judged as FCS judges them.** The rule is `prevWasAtomicEnd &&
   LastTokenPos = start` (LexFilter.fs:2713). `prevWasAtomicEnd` is set by `returnToken` for
   the last token the lex filter returned, after its rewrites. The adaptor now reads it off the
   last terminal emitted:
   - a swallowed `)`/`}` counts as `RPAREN`/`RBRACE`;
   - `@>|}` ends with `BAR_RBRACE`;
   - a byte interpolation is `BYTEARRAY`.

   It checks that terminal against FCS's `isAtomicExprEndToken` list, and checks that the last
   raw token ends at the sign. For that, `sign_fold::folds_at` is split into `folds_rightward`
   (the right-hand half, now `pub(super)`) and the raw left-hand check. That's a product
   refactor with the same behaviour; `folds_at` and `glued_to_atomic_end` are private again, as
   on `main`.
2. **End-of-file spans only for tokens that close something:** `OEND`, `ODECLEND`, `OBLOCKEND`
   and its copies, `ORIGHT_BLOCK_END`, `OBLOCKSEP`. That's FCS's `endTokenForACtxt`
   (LexFilter.fs:1527).
3. **The rest of an operator split after a type application is named by `TyparsCloseOp`**
   (LexFilter.fs:543): the exact texts, then by its leading characters, with nothing skipped.
   `is_typar_tail` detects it as a token that follows a `GREATER` of the split and starts inside
   the same raw token.

**With the fixes, the grid leaves nothing unexplained** (15,876 pins).

**The review's sources** are now in `neighbours_and_forms_read_as_fcs_reads_them`:
- `{| F = <@ 1 @>|}-1` and `-y`;
- `$"a"B-1` and `-y`;
- `do` without a final line break;
- `f<int>?+x` and `f<int>$+1`.

All pass.

## Undoing each fix (the grid regenerated from scratch, so unexplained cells show)

| Fix undone | Unexplained | What the grid shows |
|---|---|---|
| Atomic end by the returned token (back to the raw token) | 32 | e.g. `@>\|}%%1`. `$"a"B-1` and its siblings show as moved pins (`ours INT32 13..15 fcs MINUS 13..14`), not as unexplained. The neighbours test fails on all four review sign sources. |
| End-of-file spans for every empty terminal | 1,234 | — |
| Type-application tail | 40 | e.g. `f<int>$+1`. `f<int>?+y` shows as a moved pin. The neighbours test fails on both review sources. |
| Round 2's `null`, unterminated-neighbour and byte-string fixes (checked in round 2) | 1 and 24 | The byte-string fix moved 3,164 pins |

**A weakness of the explanation rule, which this showed.** A cell is "explained" when the
lex-filter comparison parts no later. Where that comparison itself parts at the same token,
an adaptor mistake there is excused: `?+` after a type application, and a byte interpolation
before a sign. The exact manifest still pins such cells with both terminals, so a change moves
a line. But a manifest regenerated while the mistake is present would record it as a pin. I
didn't tighten the rule. Tightening it would mean comparing the lex-filter streams by FCS's
token kinds, and that's the lex filter's differential to change, not this branch's.

## Manifests

| Manifest | Change |
|---|---|
| `fsyacc_terminal_pairs.txt` | 10,856 → 15,876 pins, for the new families. Round 2's cells are unchanged by these fixes, apart from those listed above. |
| `fsyacc_terminals_corpus.txt` | One line moves: `du_with01.fs`, from `ours OBLOCKBEGIN 179..185` to `185..185`, against FCS's `181..185` |
| The other two terminal manifests | No change |

`du_with01.fs` is a file ending `  with` without a final line break. Its block begin was
widened before and isn't now. FCS gives it the `with`'s own span, which our lex filter doesn't
write. It was pinned before this round as a span difference, and it still is; only our side
changed.

**Refusals:** the widened grid found no class I couldn't settle, so the adaptor refuses
nothing. If round 3's review finds a real defect, I'll take the refusal route you describe.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `08830f12`:
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1350 unit and 4178 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok. `decl-sequence-streams` runs the
  widened grid.
- `cargo test -p borzoi-oracle-harness` (257 + 7, the hostile table among them) and
  `borzoi-sema`'s `fcs_dump_unresolved_sdk::`: ok.
