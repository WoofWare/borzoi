# Report: #1119 (part), no generator under `crates/cst/src` is still pending

Branch `claude/no-pending-cst-generators-1119`: one commit, **`cd617d5`**, on
`origin/main` at `9f8a24a` (see "Round 2"; it was `3330249` on `bf50daf`). This is one slice of #1119, as in the overnight
commit.

## Has `main` solved it?

No. On `main`, `boundaries.tsv` still has these eleven `crates/cst/src` rows as
`pending 3`. After this commit no `crates/cst/src` row is pending.

## The port

`git cherry-pick e03a19f70` (from `origin/claude/night/train-tooling-local`).

**Conflicts:**
- **`.gitattributes`**: `main` added `directive_run_grid.txt` beside this
  commit's seven `hostile/*.txt` manifests. Kept both.
- **`crates/oracle-harness/src/hostile/boundaries.tsv`**, in two blocks:
  took the commit's eleven rows, and kept the rows `main` has added since
  (`lexer/ident.rs`, `tests/all/directive_run_grid.rs`).
- **`coverage.rs`'s `PENDING_BACKLOG`**: `main` has `(2, 81), (3, 234)`;
  the commit had `(2, 83), (3, 224)`, written against the older counts. I
  recounted the merged table: **81 at level 2 and 223 at level 3**, so the
  ceiling is `(2, 81), (3, 223)`. Level 3 drops by eleven, as the commit
  claims.

**Does the argument still hold?** The rows describe the tests in their
files. Those files merged without conflict, and each census's manifest
passes in the cst suite (below). The table's own checks
(`borzoi-oracle-harness`'s coverage tests, the ceiling among them) pass on
the merged table.

## The finding (P2, `language_version.rs:425`): real, fixed

`check_ascii_case_insensitive` resolved only `text.to_ascii_lowercase()` and
`text.to_ascii_uppercase()` and compared those two. A resolver that read the
text as written differently from both forms passes it.

**Showing it.** A blunt product mutation (refusing any mixed-case text) is
caught anyway by the existing example test `case_insensitive` (`Preview`),
so it doesn't isolate the property's gap. Instead I made the check take its
resolver (`case_insensitive_under`), with `check_ascii_case_insensitive`
calling it with the real one. A new unit test,
`the_case_check_reads_the_text_as_written`, hands it a resolver that refuses
mixed case. Such a resolver agrees with itself on the lower- and upper-cased
forms, and the check must reject it on `Preview`.

**With the overnight comparison** (original not compared), that test
**fails**: the check passes the bad resolver. **With the fix** (the original
compared with its lower case, then lower with upper), it passes, and so do
the property, the hostile-value pass and all 13 `language_version` tests.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `cargo test -p borzoi-cst --lib -- language_version`: blunt product mutation, with each check | `case_insensitive` FAILED either way (why it isn't the demonstration) |
| the same with the new test, the overnight comparison, and the real resolver | `the_case_check_reads_the_text_as_written` FAILED |
| the same with the fix | 13 passed |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings`; `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean, both |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst -p borzoi-oracle-harness` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema -p borzoi-oracle-harness` | cst lib 1356, all 4171 (71 ignored); oracle-harness lib 260 (4 ignored) and its other targets 7, 15, 5, 1; print 55 + 5; sema lib 370, all 1924 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok; no manifest moved |

## Not checked

- The rest of #1119 (every other pending row, the per-input-type check), as
  the commit says.
- I did not re-derive the eleven rows' hostile decisions; they are the
  overnight commit's, and their censuses pass.
- CI's lint job as a whole. I ran the oracle-harness tests that hold the
  table.

The trailer is `Co-Authored-By: Claude Opus 5.5`, the model this session
runs as.

## Round 2: the review of `98e0e9e` (the coordinator's copy, on `9f8a24a`)

The branch is now **`cd617d5`**: `98e0e9e` amended, with its credit lines
kept, force-pushed with a lease over `3330249`. All three findings were real.

### 1. P2: `directives/expr.rs` was `not-applicable`, but `parser_is_total` takes any text

`parser_is_total`'s strategy is `[\x09\x20-\x7e]{0,40}` or `(?s).{0,40}`:
line breaks, BOMs and NULs included. A `#if` condition is the rest of a
source line, so its kind is source text. The strategy is now
`arb_condition_text()`, and a new test, `parser_is_total_over_hostile_source`,
runs the parser's totality through `source::sweep` (census
`if_expr_source`, manifest `crates/cst/tests/manifests/hostile/if_expr_source.txt`,
added to `.gitattributes`). It takes three fixed conditions (`""`,
`A && B`, `!(A || B) // c`) under every mutation, then
`arb_condition_text()`'s texts with a mutation in one of `RATE`. Every
source dimension is owed and reached. The row is now
`draws if_expr_source=source`.

### 2. P2: `warn_directives.rs` credited mutations the line split loses

The census was credited by `source::sweep` before the text was split into
lines for `match_directive`. I checked every mutation of the source alphabet
against the split (cut at `\n`):
- **Survive** (a line reaches the matcher that the unmutated text did not
  hand it): every appended line (the line directives, the lookalikes, the
  script directives, the tool defines, the NUL, the U+2028 comment), the 32,768
  blanks (one long line), the BOM (it heads the first line), `\r\n` (the
  `\r` stays on each line) and bare `\r` (no `\n` to cut at, so the whole
  text is one line).
- **Lost**: only `AppendRepeated(b"\n", 100_000)`, which becomes empty
  lines. (The non-UTF-8 byte never reaches the matcher at all: `mutated`
  drops it as no text, here as in `source::sweep`, and the not-text
  dimension is reached by the NUL.)

**No dimension is lost whole**: long-run is reached through the blanks.

**The fix.** The test now runs its own loop over the alphabet
(`source::alphabet`, `mutated`, `sample`, `GENERATED_TEXTS`, as
`source::sweep` does). A mutation is credited to its dimension only where
`survives_the_cut(base, mutated)` holds, that is, where it hands the matcher
a non-empty line its base did not. Otherwise the draw is recorded as the
harness's own text. The generated pass must still reach every owed
dimension. The manifest didn't move.

A new unit test, `only_the_empty_lines_are_lost_in_the_cut`, pins the list
above: on three bases, every mutation survives but the line feeds.
**Mutation:** with `survives_the_cut` crediting any change, that test
fails.

**The other six that draw**, checked for where the draw is counted and what
lies between it and the code under test:
- `driver.rs`: the whole text, to the driver under three symbol sets; the
  reference properties only on texts the reference reads, with the outcome
  saying so.
- `line.rs`: the whole text, to the recogniser at every character boundary.
- `position_tests.rs`: the whole text, lexed and filtered.
- `tabs.rs`: the whole text, parsed.
- `expressions.rs`: the whole text, parsed.
- `language_version.rs`: the rendered value, whole, to
  `from_lang_version_text`.

None splits or drops the text before its subject.

### 3. P3: `lexfilter/undentation_tests.rs`'s row spoke only of the context stack

`while_bang_filters_as_while` builds source too: a grid of `while!` loops
over body columns and `done` placements. The row now names it. It is a
closed table compared with the same text spelt `while `, one text in two
spellings, which a hostile mutation would change alike. So it stays
`not-applicable`, with that reason.

### Every generator in the eleven files, against its row

Listed by a scan for test functions that take a strategy, seed a run, or
loop over tables to build input, then read by hand:

| file | row | generators |
|---|---|---|
| `directives/driver.rs` | draws `driver_source` | ten proptests over `arb_program` (`driver_is_total` … `captured_generated_lines_are_ascending`); the census runs all ten properties over the same generator plus mutations |
| `directives/expr.rs` | draws `if_expr_source` | `parser_is_total` (any short text, now under the census); `canonical_string_round_trips`, `surrounding_whitespace_is_ignored`, `trailing_line_comment_is_ignored` and nine `eval_*` laws over `arb_expr` and `arb_symbols`, trees of a closed condition grammar and its printed text |
| `directives/line.rs` | draws `line_source` | totality, range and anchoring over `arb_source` (under the census, at every offset); `well_formed_if/elif_round_trips` (closed grammar); `line_with_digits_round_trips`, `bare_numeric_line_round_trips`, `warn_numbers_round_trip` (numbers and blanks); **`nowarn_swallows_anystring` and `warnon_swallows_anystring`**, whose `rest` is any one-line text (`[^\n\r]{0,40}`) |
| `directives/line_store.rs` | not-applicable | `remap_matches_reference`, `remap_none_iff_no_directive_precedes` (stores of `#line` directives, closed) |
| `language_version.rs` | draws `lang_version_values` | `never_panics` (any text) and `ascii_case_insensitive`, both held by the census's check over hostile values; `display_roundtrips` (the closed enum) |
| `lexfilter/position_tests.rs` | draws `position_source` | `positions_match_reference_oracle` over `arb_source`, under the census |
| `lexfilter/undentation_tests.rs` | not-applicable | `undentation_cache_matches_reference` (context stacks), `deep_pure_skip_run_jumps_to_limit` and `deep_run_preserves_new_ctxt_arm` (context tables), `while_bang_filters_as_while` (now named) |
| `parser/tests/expressions.rs` | draws `operator_chain_source` | `cast_chains…` and `cons_chains_are_lossless_and_panic_free`, under the census; `join_in_after_a_let_rhs_is_the_joins_in` loops over a fixed table of sources |
| `parser/tests/tabs.rs` | draws `tabs_source` | `tab_diagnostic_spans_are_maximal_tab_runs_off_directive_lines`, under the census |
| `parser/tree_builder.rs` | not-applicable | `ops()`, builder operations, under two proptests |
| `parser/warn_directives.rs` | draws `warn_directive_source` | `match_directive_is_the_regex` over `arb_directive`, under the census; three table loops over closed alphabets (`a_defeated_match…`, `…on_every_short_directive`, `the_identifier_ends_at_exactly_dotnet_white_space`) |

**One I'd flag, not fixed here:** `line.rs`'s two `*_swallows_anystring`
properties hand the recogniser `#nowarn{sep}{rest}` with `rest` any one-line
text. The `line_source` census holds the recogniser itself over hostile
source (totality, range, anchoring) at every offset, so the subject is
covered. But the "swallows the rest" property is not run over hostile text,
which can't contain a line end inside `rest` anyway. A `draws` row has no
room to say so.

### Is a mechanical check cheap?

Partly. `coverage::scan` already reads each file's tokens, so counting the
`proptest!` blocks, the test functions with a `… in <strategy>` parameter,
and the `TestRunner`/`new_tree`/seeded uses in a file is cheap. A row could
then say how many it covers. The table loops are not cheap to count: they
carry no marker (this round's `while!` grid is one), and telling a loop
that builds input from one that iterates over results needs more than
tokens. So a count would catch finding 1's kind (a second proptest) and not
finding 3's (a second table loop). It belongs to the rest of #1119; not
built here.

### Commands (round 2)

| command | result |
|---|---|
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --lib -- directives::expr` | 40 passed; wrote `if_expr_source.txt` |
| `cargo test -p borzoi-cst --lib -- warn_directives` | 12 passed; with the `survives_the_cut` mutation, `only_the_empty_lines_are_lost_in_the_cut` FAILED |
| `cargo test -p borzoi-oracle-harness --lib hostile` | 88 passed |
| `cargo fmt --check`; workspace clippy; `cargo clippy -p borzoi-cst --lib`; `cargo doc` (both feature sets) on cst and oracle-harness | clean |
| `cargo test -p borzoi-cst -p borzoi-oracle-harness` | cst lib 1364, all 4200 (73 ignored); oracle-harness lib 260 (4 ignored) and 7, 15, 5, 1 (a first run died when I cleared build files under it, and was rerun) |

Not re-run in round 2: sema, print and the corpus sweeps. The round
changes only test code inside `borzoi-cst`'s library and the table; no
product code moved since round 1, where they all passed.
