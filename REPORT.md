# Report: 2b, the lex filter records each token it swallows (#2)

**Branch:** `claude/swallowed-tokens-2b`, one commit `80abcf9a8c352ca2801042eb58cba89d22be1bf8` on `claude/fsyacc-tables-2a`
at `6a41e83d` (the copy of 2a on `origin` now, on `main` at `3811aca4`). It was the overnight
change's swallowed-token part, with the lookup rewritten and the message rewritten.

## What's in it

- **Product:** `Filter::swallow`, the one place the four drop sites go through
  (`head_transitions.rs`, `interp_parens.rs`, and two in `pushes.rs`). It sets
  `last_real_end` as each site did before. The filter also counts the tokens it emits.
  The parser's path records nothing: `filter_collect` and `FilterRun` are as on `main`
  (`FilterRun` has no `swallowed` field), and the filtered stream doesn't change.
- **Test-only, though `pub`:** `lexfilter::filter_collect_swallowed`, which returns the run
  and the dropped tokens (`Swallowed { kind, raw_index, filtered_index }`). Only tests call it.
  It's there so that 2c can rebuild FCS's terminal stream.
- **Tests:** `lexfilter/swallowed_tests.rs`, and the property in
  `tests/all/common/swallowed.rs`, which runs on every lex-filter fixture and in the ignored
  corpus sweep `parser_corpus::swallowed_tokens_partition_the_corpus`.
- `offside_pops.rs` is untouched.

## Review finding fixed here: 2, a binary search per swallowed token

**Shown first:** I counted the probes of the overnight lookup (`partition_point` over the raw
table, once per swallowed token).
- 60,000 nested `(`…`)`: 1,014,469 probes for 60,000 swallowed tokens in 120,008 raw tokens.
- Nested `{`…`}`: 1,134,466 probes over 480,008 raw tokens.
- Parentheses one per line: 1,095,154 probes over 300,006 raw tokens.

So it's n log n, about 17 probes per token. The overnight branch also collected the list
on the parser's own path, in `filter_collect`.

**Fix:**
- Only `filter_collect_swallowed` keeps a log.
- `swallow` moves a cursor forward over the raw table, counting its steps. The filter drops
  tokens in source order, so the cursor never goes back.
- It asserts that the token at the cursor is the one being dropped (same span).

**Held by a count of work, not timing:** `placing_dropped_tokens_reads_the_raw_table_once`
nests 60,000 parentheses. It asserts that the cursor stepped over fewer tokens than the
120,008 in the raw table, and that 60,000 tokens were dropped.
`filter_collect_records_no_dropped_token` checks that the parser's path keeps no log.

## Figures in the message, checked

- 1,014,469 probes, 60,000 dropped, 120,008 raw: from the run above, on the overnight lookup.
- The drop sites and FCS's handling (`GetToken` for `)`/`}`, `insertComingSoonTokens`):
  read against `LexFilter.fs` in the pinned F# source.
- Mutation: I replaced the `type` site's `self.swallow(SwallowedKind::Type, &tt)` with the plain
  `self.last_real_end = tt.span.end`. `a_paren_and_a_type_are_swallowed_in_place` failed, and
  the 31 other `swallowed` lib tests passed. Reverted, all 32 pass. (Rerun on the final commit.)

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On the commit as first cut, on `fa9e47c1` plus the first 2a. The diff of this commit is the same
on the new base.
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs: ok.
- `cargo test -p borzoi-cst`: 1347 unit and 4169 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok, including
  `swallowed_tokens_partition_the_corpus`.
- `cargo test -p borzoi-sema`: 370 unit tests pass, 1922 integration tests pass, 1 fails:
  `fcs_dump_unresolved_sdk::every_mode_is_asked_or_resolves_no_script` (2a's
  `parser-tables` mode wasn't in its table).
- `cargo test -p borzoi`: 1161 unit tests pass, 770 integration tests pass, 1 fails:
  `fcs_bridge::fcs_dump_handles_a_non_trivial_source` (serde_json's recursion limit, on
  fcs-dump's own `Program.fs`, which 2a deepened).
- Sweeps for sema: `resolve-corpus`, `attr-resolution`, `silent-region`, `auto-open-member`,
  `infer-corpus-diff`, `infer-corpus-dump`, `infer-incremental`: ok. The background job's
  two-hour limit cut the run off during `infer-extension-damage`.

Both failures were in 2a, not this commit. `origin`'s 2a, at `6a41e83d`, has a row for
`parser-tables`, and `main`'s #2133 makes the lsp test dump a source of its own. I restacked
on that.

On the new base, at `80abcf9a`:
- Workspace clippy: ok.
- `fcs_dump_unresolved_sdk::` (sema, 4 tests) and `fcs_bridge::` (lsp, 3 tests): ok. The two
  failures above now pass.
- Sweeps cut off before: `infer-extension-damage`, and lsp's `lsp-parser-corpus`,
  `path-equal-buffers`, `xml-doc-shipped`, `xml-doc-source` and `inheritdoc`: all ok.
- I didn't rerun the full `cargo test -p borzoi-sema` / `-p borzoi` on the new base. Apart
  from those two tests, they had passed.
- Then I amended the commit: the three comments this commit adds in `pushes.rs` and
  `head_transitions.rs` named a `FilterRun::swallowed` field this commit doesn't have. They
  now name `Filter::swallow`. Only comments changed; `cargo fmt --check` and the
  `swallowed` lib tests pass after it.

## Not checked

- The corpus property runs at three shape representatives, not at every version band.
- Whether the first-cut drop positions match FCS where its expression-context unwind pops
  something, before a `type` or `module`. The message says this isn't modelled.
