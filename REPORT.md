# Report: 2c round 4, the terminal stream FCS's parser reads (#2)

**Branch:** `claude/fsyacc-terminals-2c`, one commit `2c05c792` on `main` at `bf50dafa`. Started from
round 4's review head `f5ce85c2` (your `:` operator character and the `terminals`-symbol request
fix included); its two credit lines are kept.

## 1. The narrower claim: not taken, because 2e grades those spans

As you asked, I checked before narrowing.

**2e does use them.** `fsyacc_units.rs`'s `unit_differences` keys each kept unit by
`first_token(starts, terminals[u.first].span.start)`, the first source token at or after the
span of the unit's **first terminal**. It keys a nested module's scope the same way
(`Scope::Nested(i)` → `at(i)`). A unit's first terminal is often a copy:
- `typeKeyword: TYPE_COMING_SOON typeKeyword | TYPE_IS_HERE | TYPE` and the same for
  `moduleKeyword` (pars.fsy:7329–7338);
- so every `Types` unit's start, and every nested module's start and scope, is read off a
  `*_COMING_SOON` copy's span;
- in error recovery a unit can also begin at an inserted virtual token.

**2d and 1419 don't.** 2d's engine reads names only: no `span` in `engine.rs` or
`fsyacc_engine.rs`. 1419 doesn't use the adaptor.

So, by your condition, I didn't narrow. If you want the narrower claim anyway, 2e would need to
key units differently, for example by the terminal's `filtered_index` (below), which every
terminal now has.

## 2. Finding 1 (P2): a dedented `>` before an operator's rest

**Shown first:** `let x = f<int⏎    >?+1` was ours `PLUS_MINUS_OP`, FCS `PREFIX_OP`.

**Fix:** `is_typar_tail` goes by the raw operator: the token starts inside a raw token, and
everything of that raw token before it is `>`. Block ends between the `>` and the rest no longer
matter. The source is in the neighbours test.

## 3. Finding 2 (P2): block ends before a folded sign. Not an adaptor difference; held as the lex filter's.

**Shown first:** `let f () =⏎    let x = 1⏎    -42`: ours `OBLOCKEND_COMING_SOON 29..30`, FCS
`29..32`.

**What I did first:** I widened every block end written at a folding sign to the folded literal's
span. It passed the grids (6 corpus pins went).

**What the random search showed:** that rule is wrong. The search found
`let=  """⏎"""+1`, where FCS keeps the block ends at the sign (`13..14`) and still folds the sign.
From LexFilter, the order is:
1. FCS's offside rule checks the sign first, with an infix operator's leniency (its length + 1).
2. If the sign itself is offside, FCS writes the block ends at the sign. They're returned
   before it, so the last token returned isn't atomic, and the sign folds.
3. If it isn't (the review's `-42`, aligned with its `let`), nothing is popped. The sign folds,
   and the folded literal, no longer an infix operator, is offside, so the block ends take its
   span.

So the span depends on the offside rule's infix leniency, which is the lex filter's to model.
Our lex filter writes these block ends at the sign. **In the review's case its own stream already
parts from FCS's there**, so it's a lex-filter difference, which the gradings pin and explain.

**What's in the commit:**
- I removed the widening.
- `a_block_end_before_a_folded_sign_is_the_lex_filters` holds both cases. The review's source
  is explained by the lex filter's own difference. The search's source agrees with FCS outright.
- An interim change that skipped the block ends when judging "the last token returned" was also
  wrong, for the same reason; that's reverted too.

## 4. The explanation rule: by stream position, not bytes

The mutation runs showed the old rule was blind to virtual-token spans. A difference was
"explained" when the lex-filter streams parted at a byte offset no later than the terminal's
start (round 3: its end). With the closing-token span fix undone, the search found nothing.
A virtual token whose span the adaptor widens hides behind the lex filter's own end-of-file
block-end difference, somewhere on the same line.

Now:
- Each `Terminal` records the filtered token it comes from (`filtered_index`: the token's own,
  a dropped token's copies the one they come before, `EOF` the stream's length). It's a
  test-only field, set in one place per loop.
- The lex-filter comparison reports where it parts as the same index:
  `common::filtered_stream_divergence_index`, which carries an origin for every normalised token,
  the dropped tokens' `_IS_HERE` included.
- A terminal difference is explained when the lex-filter streams part at or before its token.
- For a terminal FCS's lex filter chooses by the next token (adjacency and the operators it
  would otherwise be, a folded literal, `BAR`/`BAR_JUST_BEFORE_NULL`), parting at that next
  token also counts. The search found the case: `-.#1`, where FCS's lexer reads `#1`
  differently from ours, the lex-filter streams part at the `#`, and FCS's `-.` isn't adjacent.
- The copy exemption is gone: the lex-filter stream now holds every block end and every dropped
  token's marker.

`explained_by_the_lex_filter` is in `common`, and both grids and the search use it.

**Effect on the manifests:** none. `fsyacc_terminal_pairs.txt` 15,943 pins,
`fsyacc_terminals_corpus.txt` 81 files (10 `fcs-accepts`), `fsyacc_terminals_grid.txt` 494: the
same as the review head. Every grid passes with nothing unexplained under the stricter rule.

## 5. The random search

`tests/all/fsyacc_terminal_search_sweep.rs`, with a `boundaries.tsv` row (`not-applicable`).

**Seeds:** a window of 1–12 lines of a random corpus file, or a random cell of the pair grid.

**Edits:** 1–3 of the following:
- delete, repeat or swap a token;
- join two tokens, or split one;
- dedent or indent a line;
- break a line before a token (to column 0, 1 or 4);
- cut the source short.

**Grading:** `fsyacc_terminal_pairs_grid::grade`, names and spans, with the rule above.

**Shrinking:** unexplained finds are shrunk by lines, then tokens, then characters, keeping the
same pair of terminals. They're grouped by that pair, and the smallest witness is kept with its
case seed.

**Declined:** a source holding `#if`/`#else`/`#elif`/`#endif`, counted (about 0.45% of cases).
Its terminals are compared under a `.fs` file's symbols, but FCS's lex-filter stream comes only
under none. The first run found 4 classes from a stray `#endif` before `#if COMPILED`, all of
that kind.

**Runs:**

| Run | Cases | Seed | Unexplained |
|---|---|---|---|
| Final, on the final code (~32 min) | 5,848,064 | 271828 | **0** |
| Earlier, before the rule's final form (~32 min) | 5,810,432 | 90210 | 1: the folded-sign block ends of §3 |
| Before that (35 min, with the weaker byte rule) | 6,034,688 | 31337 | 0 |

**Undoing each fix** (3 minutes of search, seed 4242, about 520,000 cases each; and the whole
pair grid regenerated):

| Fix undone | Search finds | Pair grid |
|---|---|---|
| Round 4: dedented `>` (back to "the filtered token before is `GREATER`") | `let=f<⏎>$/` | nothing (no cell dedents a `>`) |
| Round 3: sign adjacency by the returned token (back to the raw token) | 5 classes: `@>\|}&y`, `@>\|}&&y`, `@>\|}%y`, `@>\|}+y`, `@>\|}+1` | 32 unexplained |
| Round 3: end-of-file spans for closing tokens only | `do` | 10 unexplained |
| Round 3: typar tail naming | `t<t>$^`, `f< >$/`, `f<t>$+` | 40 unexplained |

The shrunk finds are in `neighbours_and_forms_read_as_fcs_reads_them`. Round 4's second finding
isn't an adaptor difference (§3).

**Seeded run:** `seeded_search_finds_nothing_unexplained` runs 100,000 cases from a fixed seed in
the `decl-sequence-streams` step (about half a minute), beside the pair grid.
`BORZOI_TERMINAL_SEARCH_SECONDS` / `_SEED` run it longer.

## 6. What I didn't do

- I didn't measure which name differences the span-only pins hide (10,855 of the grid's 15,943,
  22 of the corpus's 81), which you asked about for the narrowing. That only matters if you
  narrow, and that's your call after §1.
- The rate (about 3,000 cases a second) surprised me, so I checked the search can find things:
  the table above shows it does.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `a1cd685c`, which `2c05c792` changes only by two clippy fixes (a type alias for
`filtered_streams_with_origins`'s return, and the seed constant written `0x005e_ed2c`, the same
value) and the message:
- `cargo fmt --check`; featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p
  borzoi-cst` runs: ok.
- Workspace clippy: 2 errors, the two above. On `2c05c792` it passes.
- `cargo test -p borzoi-cst`: 1350 unit and 4181 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok. `decl-sequence-streams` runs 4 tests:
  the declaration grid twice, the pair grid, and the seeded search (100,000 cases, 479 declined,
  0 unexplained).
- `cargo test -p borzoi-oracle-harness` (the hostile table) and `borzoi-sema`'s
  `fcs_dump_unresolved_sdk::`: ok.
- `bash tools/cst-grid-base.sh origin/main` (`main` has the tables but not the adaptor): exit 0,
  all 7 bases written (reverted).

On `2c05c792`: workspace clippy ok; the `fsyacc_` and `lexfilter` groups (241 tests) and the
seeded search pass.
