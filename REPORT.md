# Report: #1119 (part), no generator under `crates/cst/src` is still pending

Branch `claude/no-pending-cst-generators-1119`: one commit, **`3330249`**, on
`origin/main` at `bf50daf`. This is one slice of #1119, as in the overnight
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
