# Report: 2a, FCS's parser tables (#2)

**Branch:** `claude/fsyacc-tables-2a`, one commit `dfee7800d9ca67cf75a0e4e37d695d012d5a5bfd`
on `origin/main` at `fa9e47c1`. It was the overnight `185a57b`, with the message rewritten.

## What's in it

- **Product: nothing.** The tables are in `crates/cst/src/parser/fsyacc/tables.rs`, behind
  the test-only feature `fsyacc-reference`, which only this crate's own tests turn on (its
  self dev-dependency). The featureless build compiles none of it.
- **Tests:** group `fsyacc_tables` (`checked_in_tables_are_fcs_s`,
  `productions_are_pars_fsy_s`), plus a new `fcs-dump parser-tables` op in
  `tools/fcs-dump/Program.fs`, a `crates/cst/AGENTS.md` paragraph and the feature in
  `crates/cst/Cargo.toml`.

## Review finding fixed here: 5, `tools/cst-grid-base.sh` against an older parser

**Shown first:** from this branch, before the fix, `bash tools/cst-grid-base.sh origin/main`
failed to compile the copied tests over `main`'s parser:
`error[E0432]: unresolved import borzoi_cst::parser::fsyacc` at `fsyacc_tables.rs:15`.

**Fix:** `fsyacc_tables.rs` opens with an inner `#![cfg(feature = "fsyacc-reference")]`.
A revision without the tables has no such feature, so the group compiles empty there. It
gets an `unexpected cfg` warning there, and the script doesn't deny warnings. The `mod` line
in `main.rs` stays unconditional. An outer `#[cfg]` on it, which I tried first, fails
`all_case_groups_are_declared`: the guard refuses gated `mod` lines and documents an inner
`#![cfg(...)]` as the intended way to gate a whole file, as the LSP's `#![cfg(unix)]` groups do.
The later branches gate their FsYacc groups and items the same way.

**After:** `bash tools/cst-grid-base.sh origin/main` exits 0 and writes all 7 base files.
- The base files it writes differ from the checked-in ones (9 files, +52 −1668). That's
  because `main`'s bases were generated at `e0dc0dfc` and `main` has moved since, not
  because of this branch. I didn't commit them.

## Figures in the message, checked

- 211 terminals, with `error` at tag 208, `<none>` at 209 and end of input at 210
  (`TAG_OF_ERROR_TERMINAL`, `END_OF_INPUT_TAG` and `TERMINALS` in the file).
- 1280 productions (the length of `REDUCTION_SYMBOL_COUNTS`).
- The start state is 2 (`IMPLEMENTATION_FILE_START_STATE`).
- FCS is 43.13.101, as `tools/fcs-dump/fcs-dump.fsproj` pins it.
- "Changing one entry of the reduction lengths fails both": I incremented the first entry
  and both `fsyacc_tables::` tests failed; then I reverted it.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

- `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`,
  `cargo clippy -p borzoi-cst --lib -- -D warnings`, and both `cargo doc` runs
  (`-D warnings`, with `--all-features` and featureless): ok, on the final commit.
- `cargo test -p borzoi-cst` on the version with the outer `#[cfg]`: 1343 unit tests and
  4168 integration tests passed, and 1 failed (`all_case_groups_are_declared`, described
  above). On the final commit I reran `all_case_groups_are_declared` and `fsyacc_tables::`:
  ok. The final commit differs from the full run only in that gate (`main.rs`, and the head
  of `fsyacc_tables.rs`).
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok, on the outer-`#[cfg]` version
  (which has the same test code otherwise).
- `bash tools/cst-grid-base.sh origin/main`: ok on the final commit. The first two tries
  failed because the disk filled up (spare target directories); I deleted them and reran.

## Not checked

- macOS.
- Codex review.
- `sema`/`lsp`: nothing outside the test-only feature changes.
