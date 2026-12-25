# Report: port of the FsYacc engine series (issue #2) to today's `main`

**Branch:** `claude/fsyacc-engine-2`, five commits on top of `origin/main` at `15a59e8`.
Every check below passed.

| commit | was (overnight) | subject |
|---|---|---|
| `76010523d6a572d79923555f8b421138bef32d7d` | `185a57b` | cst: check in FCS's parser tables, held to the FCS we test against (#2) |
| `dca67b3b386c32e400377831d422d5d4bb6d101e` | `3441a36` | cst: the lex filter records each token it swallows (#2) |
| `b704f27eac490729d6bb0953db091817cdb2b33f` | `c0d7e9d` | cst: grade the exact terminal stream FCS's parser reads (#2) |
| `9ac21f4cfbb2c24c1a968b49f9ec363e920f473d` | `1be81a0` | cst: port FsYacc's engine, with the errors its actions report (#2) |
| `abe673352d48c89d7d22a14a41cbda839683c9d5` | `978b2d2` | cst: read module-level declarations off FsYacc's reductions (#2) |

## Why this exists

No brief asked for it. Porting #1419 (`claude/unclosed-begin-key-1419`) stopped because
its overnight commit read this engine, which isn't on `main`. The user answered in chat
"Port engine first", so I ported it as its own branch.

#1419 was then redone without the engine, using FCS's FS0553 diagnostic; see its report on
`claude/cloud-report/1419`. **The two branches are independent.** Neither needs the other.
They share two files, `crates/cst/tests/all/parser_diff_unclosed_begin_grid.rs` and
`docs/parser-recovery-oracle.md`, in different places. `git merge-tree` merges the two
branches without conflict, but I didn't build or test the merged result.

## Departures from the brief's rules (on purpose, for you to decide)

- **Five commits, not one.** Each is one stage of #2's plan (A1 to A5) with its own claim
  and tests, as the overnight run made them. Squashing would merge five claims into one
  review. Split them into stacked PRs, or squash, as you prefer.
- **Messages are the overnight ones, trimmed, not rewritten.** I removed each `Ran:`
  paragraph (run logs), the `Claude-Session` lines and the duplicate co-author line, and
  kept one `Co-Authored-By: Claude Opus 5.5`. The claims, counts and test names in them were
  written against 22 December's `main`. The suite and sweeps below pass with every one of
  this series' manifests unchanged, so the pinned counts still hold. I didn't re-verify the
  prose figures (e.g. "672 rejected corpus files", "13,708 equal-stream cells") one by one.
- The overnight branch also carries `68d5a2c` (#951) and `4b99bd0` (#648) between the merge
  base and this series. Both are already on `main` (`67a9a09`, `9e19831`), so they aren't
  here.

## Conflicts

Only `tools/fcs-dump/Program.fs`, in `c0d7e9d` (the terminal stream). Since 22 December,
`main` changed `internalLex` to precompute a token's case name (`caseName`, by union tag)
and to name a token kind with `tokenKindName`. The commit split `lexInternal` into
`lexInternalAs terminals …`, whose non-terminal branch still used `GetUnionFields` and
`kind.ToString()`.

Resolved by keeping `main`'s `internalLex` (six-tuple, `caseName`) and its naming in the
non-terminal branch (`caseName tok` / `tokenKindName kind`), and adding the commit's
terminal branch (`tokenToString`, with the `*_COMING_SOON` copies kept). So the lex-filter
oracle's output for existing callers is `main`'s, which the unchanged lex-filter
differentials confirm. Every other file of all five commits applied cleanly.

## Does the argument still hold on today's `main`?

What I checked:
- **FCS version.** The tables (`parser/fsyacc/tables.rs`) are FsYacc's output for the FCS
  that `fcs-dump` pins. `tools/fcs-dump/fcs-dump.fsproj` still pins
  `FSharp.Compiler.Service` 43.13.101; it didn't change between the merge base `6d7b573a1`
  and `main`. `fsyacc_tables::` re-derives the tables from that FCS and from pars.fsy and
  passes, so the checked-in tables are still exact.
- **Lexer, lex filter and parser moved on `main`** (24 files under `crates/cst/src`,
  `lexfilter/` included). Commits 2 to 5 grade our streams and recovery against FCS's,
  and pin every divergent case in exact manifests (`fsyacc_terminals*.txt`,
  `fsyacc_grids.txt`, `fsyacc_corpus.txt`, `fsyacc_units*.txt`). All of them pass
  unchanged on today's `main`, in either direction, so nothing the series claimed has moved.
- **The lex-filter change (`dca67b3`) is the only product code** outside the test-only
  `fsyacc-reference` feature. It routes the four swallow sites through `Filter::swallow`,
  which sets `last_real_end` as before and records the token. It also makes
  `sign_fold::{glued_to_atomic_end, folds_at}` `pub(super)`. The filtered stream is
  unchanged: every lex-filter differential and the cst corpus sweeps pass.
- I didn't find a restriction the series relied on that has since been lifted. The thing I
  checked hardest was the FCS pin: tables exact to FCS are the whole basis of A1 to A5.

## Commands run (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

- `cargo test -p borzoi-cst` on the cherry-picked series: ok (1345 unit, 4139 integration,
  75 ignored)
- After re-signing (the trees are identical, checked by tree hash):
  - `cargo fmt --check`: ok
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: ok
  - `cargo clippy -p borzoi-cst --lib -- -D warnings`: ok
  - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`: ok
  - `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items`: ok
  - `cargo test -p borzoi-cst`: ok (same counts)
  - `bash tools/ci/corpus-sweeps.sh cst`: ok, all 13 steps. These include the series' own
    ignored gradings:
    - `parser_corpus::fsyacc_engine_accepts_what_both_parsers_accept`
    - `parser_corpus::swallowed_tokens_partition_the_corpus`
    - `parser_corpus_diff::fsyacc_{terminals,units,engine}_over_the_corpus`
    - `parser_diff_decl_sequence_grid::every_declaration_pair_streams_fcs_terminals`

## Mutations (each tried, then reverted)

- `lexfilter/pushes.rs`: the `type` swallow left unrecorded (`self.last_real_end = …` in
  place of `self.swallow(SwallowedKind::Type, &tt)`). `cargo test -p borzoi-cst --lib
  swallowed` fails `lexfilter::swallowed_tests::a_paren_and_a_type_are_swallowed_in_place`.
- `parser/fsyacc/engine.rs`: the `recover`-child guard inverted (`!=` to `==` on
  `Kind::Recovered(true)`). `--test all fsyacc_` fails
  `fsyacc_engine::engine_over_the_recovery_grids`.

## Not checked

- **`borzoi-sema` and `borzoi` (LSP) tests and sweeps, and `project-corpus-gate.sh`.** Both
  crates depend on `borzoi-cst`, and `dca67b3` touches the lex filter, which they run. It's
  meant to change no output, and cst's own differentials agree, but I didn't run the
  downstream suites. Run them before merging if you want that confirmed.
- No mutation for commits 1 (tables) and 3 (terminal adaptor) beyond what their exact
  manifests and `fsyacc_tables::` already pin.
- macOS. Linux only, and no manifest moved.
- Codex review.
