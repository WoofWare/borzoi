# #763: a `.fsproj` buffer reuses the workspace's parsed imports

- Branch: `claude/fsproj-buffer-reuses-imports-763`
- Commit: `c044f560fbebd254c8f7f6596e001e60fbb540e5`, one commit on `6e70d189` (`main` when the branch was cut)
- Ported from: `c72b97365` on `origin/claude/night/train-lsp`

`main` has since gained #2064, #2065 and #2067. None touches a file this commit touches, and `git merge-tree` merges them cleanly. I did not rebase or test on top of them. #2067 changes `sdk_discovery.rs`, which buffer evaluation calls.

## Result

The change still fits `main`, and every check asked for passes on the pushed commit. Two things were added to the ported commit: one test and one deleted line in a plan (both below).

## Conflicts

Both came from #1233 (`served_build`, `SeededPass`, `ServedBuild` in the buffer path), which the night branch has and `main` does not.

- `crates/lsp/src/fsproj_diagnostics.rs`, three hunks (the import list, `evaluate_buffer`, `serve_chosen_tfm`): kept `main`'s code, return types and control flow, and added only the `documents` parameter. Nothing of #1233 came across.
- `crates/lsp/tests/all/served_reference_grid.rs`: the commit's side carried two whole tests belonging to #1233 (`a_discarded_inner_build_reports_no_missing_project`, `a_reseeded_inner_build_reports_its_own_missing_project`). `main` has never had them, so they are left out. The one call in the test `main` does have now passes the store.

`server.rs` and `workspace.rs` applied without conflict.

## Added to the ported commit

- Test `a_moved_import_a_buffer_reused_owes_its_diagnostics` (`workspace.rs`, Unix only, because it makes links). The ported tests only rewrote an import, and compared evaluations directly rather than through the check that refreshes an open buffer.
- `docs/incremental-lsp-plan.md`: removed the "Open gaps" bullet saying buffer diagnostics parse every import each time, which this commit makes false.

## Does the argument still hold on today's `main`?

Yes. I read the current code and the changes since 22 December to `borzoi-msbuild`'s `observed.rs` and `document.rs` and the LSP's `observed.rs`, and read how `read_checks.rs` and `workspace.rs` confirm reads now.

**A reused import is checked against the file's contents.** `observed::read_document` always reads the file first. `Observer::parse_document` reuses a kept document only if its whole text equals the text just read: not a stamp, length or digest. The parse is a function of the text alone, and `ParsedDocument` holds only the text's parse and digest. If the read fails (deleted, dangling link, directory), the kept document is never consulted. Both places the evaluator reads an import (`evaluator.rs`, `evaluator/directory_build.rs`) go through this function.

**The read is recorded for this evaluation.** `read_document` records the read after the reuse-or-parse decision, on both paths. Each pass has its own observer, and `parse_buffer` adds both passes' reads to the buffer's read set. `Workspace::buffer_reads` turns those into checks, and `moved_buffer_diagnostics` confirms them in every generation. The import's canonical path is a separate recorded read, so a link put in its place is noticed even if the text is the same.

**Tested, for an import an open buffer has already reused.** Each row checks that the buffer is owed fresh diagnostics, that they equal those of a workspace that has parsed nothing, and that the read set equals an empty store's. The import is then put back as it was, and all of that is checked again, plus that the original diagnostics return.

| move | diagnostics change |
|---|---|
| replaced by a text of the same length | yes |
| replaced by malformed XML | yes |
| deleted | yes |
| replaced by a directory | yes |
| replaced by a link to another text | yes |
| replaced by a link to the same text | no, but still refreshed |
| replaced by a dangling link | yes |

The buffer differs from disk by a comment, so the project-graph walk does not run and cannot supply the read instead.

## What it saves

Parses only. File reads are unchanged: every import is still read each time.

Counted with a temporary test (not committed) on an SDK-style project against the devshell's real SDK 10.0.401, after the workspace had evaluated the project once:

| project | XML parses per buffer diagnosis, before | after |
|---|---:|---:|
| `net10.0` | 106 | 0 |
| `net8.0;net10.0` (two evaluations) | 163 | 0 |

Diagnostics and read sets equalled an empty store's in both. "Before" is the number of reads that reused a document, each of which was a parse before this change. If nothing has been parsed yet, the first diagnosis still parses each import once.

## Commands and results

Tests ran under `nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search`, the rest under `nix develop --command`, except where noted.

On the pushed commit:

| command | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | pass |
| `cargo test -p borzoi --lib --bins --examples --no-fail-fast` | lib: 1148 passed, 0 failed, 2 ignored |
| `cargo test -p borzoi --test all --no-fail-fast` | 764 passed, 0 failed, 28 ignored |
| `cargo test -p borzoi --doc` | pass |

Those last three are the whole `borzoi` suite, run side by side. No manifest moved.

Failures on the way:

1. `cargo test -p borzoi --lib workspace::` failed 23 of 174. All 23 said `target/debug/borzoi is not built`: `--lib` alone does not build the helper binary. Not a defect.
2. The first full `cargo test -p borzoi` had one failure (lib 1147 passed, 1 failed; `all` 764 passed): my new test. Its fixture used a property named `Target`, which MSBuild reserves, so the project was rejected whatever the import said. Renamed to `Referenced`. No product code changed after that run.

## Mutations

Built once behind a temporary environment switch (not committed), and run without `setpriv` against the three tests of this change and two existing ones. With no mutation, all five passed.

| mutation | tests that failed |
|---|---|
| the product change undone: every pass gets an empty store | all three of this change |
| only the seeded second pass gets an empty store | `a_buffer_s_seeded_pass_reuses_its_first_pass_s_imports` |
| the server passes an empty store | `a_buffer_evaluation_reuses_...`, `a_moved_import_...` |
| a buffer pass's reads are not recorded | `a_moved_import_...`, and the existing `a_moved_input_of_an_open_fsproj_buffer_...` |
| a reused document's read is not recorded | `a_moved_import_...`, `a_buffer_evaluation_reuses_...` |
| a document reused by path alone | `a_moved_import_...`, `a_buffer_evaluation_reuses_...`, and the existing `an_evaluation_run_again_...` |
| a document reused when the lengths agree | `a_moved_import_...`, `a_buffer_evaluation_reuses_...` |

## The two open pull requests

- **#1990** (line index): also edits `fsproj_diagnostics.rs`, in other places. It merges cleanly, and the merge passes `cargo check -p borzoi --all-targets`. I did not run its tests on the merge.
- **#2060** (dated reads): conflicts in `fsproj_diagnostics.rs`, `server.rs` and `served_reference_grid.rs`. Both add a last parameter to `buffer_diagnostics` and rewrite `parse_buffer`. The ideas are compatible. #2060's `parse_buffer` makes an empty `ImportDocuments` and hands it to `evaluate`, and whichever lands second should hand it the shared store there. Keeping #2060's line as it is would silently undo this change, though the tests here would fail. `workspace.rs` merges textually, but the new tests' calls to `buffer_diagnostics` will also need #2060's `began` argument.

## Not checked

- The ignored `lsp` sweeps (`tools/ci/corpus-sweeps.sh lsp`) and the whole-project gate (`tools/ci/project-corpus-gate.sh`).
- `borzoi-msbuild`'s own tests: the crate is unchanged.
- macOS or Windows.
- Codex review, by instruction.

## For the reviewer

- The store never evicts. That was already so, but it now also keeps, for the server's lifetime, the last parse of any import typed into an unsaved buffer. This costs memory and cannot give a wrong answer.
- `parse_buffer` holds the store's `RefCell` borrowed for a whole evaluation, as the workspace's own evaluations do. The SDK and glob resolvers it calls do not reach the workspace, so it cannot be borrowed twice.
