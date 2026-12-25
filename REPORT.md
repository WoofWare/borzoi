# Report: #1473a — read the debug file's source checksums

Branch: `claude/pdb-source-checksums-1473a`
Commit: `3fac8b4eb477569e527e0dc7ea52be7416d62304`, one commit on `origin/main` at `a143e35` (fetched again right before the push; it had not moved). It replaces `4160e96` (round 0) after the coordinator's round-1 review (see the end).

Ported: `7a953344c` only. The other commits in the series go on the next two branches.

## Conflicts

None. `git cherry-pick 7a953344c` applied cleanly. The vendored registry picked up `sha2` 0.10.9 on the first `nix develop`. The lockfile diff adds only `sha2`, and `cfg-if`, `cpufeatures 0.2.17` and `digest` were already locked.

## Does the argument still hold on today's `main`?

- The commit adds a reader method and a test group. Nothing in the product calls the reader yet, so no change on `main` since 22 December can make the product wrong through it.
- I checked the APIs the test group uses on today's `main`: `borzoi_oracle_harness::msbuild_oracle::{fsc_args, FscArgsRequest, BuildInputs, BuildEnvironment, apphost}` and `borzoi_assembly::pdb::{PortablePdb, embedded_portable_pdb, codeview_pdb_reference}`. It compiled and passed unchanged.
- The ported manifest held exactly on Linux (SDK 10.0.401) before I changed anything: `cargo test -p borzoi-assembly --test all pdb_build_documents::` passed in 28.8 s. So no line in the manifest is specific to macOS or Linux.
- `tools/ci/detect-changes.sh` still routes `tools/msbuild-condition-oracle` to `msbuild` alone on `main`, so the commit's change to it still applies. `detect-changes.test.sh` passes.

## Review findings

**P1: a library is called out of date straight after a build, under a partial `PathMap`.** The code it names, `built_from.rs`, comes in on the third branch. What this branch owns is what real builds record, which the fix has to respect. So I extended the real-build grid with the settings the brief lists, each built for real with `dotnet msbuild`:

| Cell | What the debug file records straight after a successful build |
|---|---|
| `path-map-part` (`$(MSBuildProjectDirectory)/src=/_/src`) | `/_/src/Nested.fs`, which names no file. Every other source, the two generated files under `obj` included, keeps its real path, with a checksum that matches its bytes. **This reproduces P1's case exactly.** |
| `path-map` (the whole project) | as before: `/_//<file>` for the project's files, and the real path for the linked file outside it |
| `path-map-above` (the parent folder, via `GetDirectoryName`) | every source as `/_//proj/…`, and the linked file as `/_//shared/Linked.fs`. None names a file. |
| `path-map-above-dots` (`$(MSBuildProjectDirectory)/..=/_/`) | the same as `path-map-above`: fsc normalises the `..` |
| `repository` (git, plain build) | real paths, nothing mapped |
| `repository-deterministic-source-paths`, `repository-ci` | fsc gets `pathmap:<a package root>=/_1/,<root>/=/_/`, and every source is recorded as `/_//…` |
| `moved` (built in one folder, read after moving it) | every recorded path names no file |
| `edited` (`Lib.fs` changed after the build) | `Lib.fs`: SHA-256 of other bytes |

The two generated files under `obj` in every cell, and the `src/Nested.fs` row in every cell, are new rows that come from the new shape. No existing line of the manifest moved.

Conclusion for the third branch: straight after a successful build, a recorded path that names no file proves nothing. That holds under a partial, whole-project or parent path map, under every repository/CI setting, and for a build made elsewhere. It holds whether or not other recorded paths inside the project exist and match, which is what P1's `in_project` guard assumed.

Short of reimplementing fsc's path-map logic, the only safe reading I see is this: a library counts as out of date only when a recorded path names a file that exists and whose bytes differ. A missing path is no evidence either way. That rule is not a growing list of special cases. If deleted sources must also be detected, the evidence has to come from somewhere else, such as the project's current `Compile` list. That is a design question for the third branch, so I have not acted on it.

**P2: `NotADirectory`.** The code is on the third branch. If the third branch adopts the rule above (absence is no evidence), then `NotFound` and `NotADirectory` are treated alike and the finding disappears. If it keeps treating absence as an edit, the finding stands. I have not reproduced it, because that code is not on this branch.

**P2: filesystem measurements.** That code (`semantic.rs`) is on the third branch. Not applicable here.

**P2: C# test rows.** That test is on a later branch. The brief asks whether my own tests have the same weakness: a test that passes while the property it names fails. The ported grid had a weakness of that kind. No real build ever produced a checksum that failed to match, so a reader that called every checksum a match passed the grid. Only the unit test `a_checksum_is_of_exactly_the_bytes_it_hashes` caught it. The new `edited` cell closes that gap (mutation M2 below). With the `moved` and path-map cells, the grid now shows each of its three on-disk verdicts: `the file's bytes`, `other bytes` and `no file`.

**P3: `boundaries.tsv`.** Added a `not-applicable` row for `crates/assembly/tests/all/pdb_build_documents.rs`, with its reason. The other two grids the finding names, `stale_reference_answers` and `csharp_ref_assembly_env_e2e`, come in on later branches, which owe their own rows. `cargo test -p borzoi-oracle-harness --lib hostile::` passes (84 tests).

**The night's own second look (a source deleted along with its folder, or the folder renamed).** This is the same class as the `moved` and path-map cells: the recorded path names nothing. See the P1 conclusion.

## Commands and results

All run through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo test -p borzoi-assembly --test all pdb_build_documents::` (ported, before my changes) | pass |
| the same with `BORZOI_UPDATE_MANIFESTS=1`, after adding the cells (twice: once with the new cells, once with `edited`) | pass; the new rows are listed above |
| `cargo fmt --check` | **failed the first time** (one `cell(…)` call needed wrapping). Fixed with `cargo fmt`; passes on the final commit. |
| `bash tools/ci/detect-changes.test.sh` | pass |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | pass (84); rerun on the final commit: pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass; rerun on the final commit: pass |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass; rerun on the final commit: pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-assembly --no-deps --document-private-items` (no features) | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-assembly` | pass (592 unit, 494 integration, 6 ignored); rerun on the final commit: pass |
| `cargo test -p borzoi` | pass (1161 unit; 770 integration, 28 ignored; the rest small), 21.6 min |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass, 11.6 min |

`cargo test -p borzoi` and the lsp sweeps ran on the commit before the `edited` cell and the fmt fix. Both of those later changes touch only `crates/assembly/tests/`, which `borzoi` does not build, so I did not rerun them.

## Mutations

Each was applied to `crates/assembly/src/pdb/metadata.rs` and then reverted.

- **M1.** A SHA-256 algorithm read as unknown (`document_checksum` returns `MalformedDocumentChecksum`). Caught by `pdb_build_documents::real_builds_record_their_sources_checksums`, which panics on the first cell.
- **M2.** Every SHA-256 checksum matches any bytes. Caught by the unit test `a_checksum_is_of_exactly_the_bytes_it_hashes`. Since the `edited` cell was added, it is also caught by `pdb_build_documents`. Before that cell, the grid alone missed it.
- **M3.** Every row read as recording no checksum. Caught by `pdb_build_documents`.

## Not checked

- macOS. The manifest was generated on Linux, but the ported lines held unchanged and the new lines contain no platform-specific paths.
- A `#line` target that does exist, and an SDK other than 10.0.401.
- A repository with a remote. Without one, SourceLink still maps the repository's root, as the `repository-*` rows show.
- `tools/ci/project-corpus-gate.sh`. This change does not alter anything the LSP answers.
- The full workspace `cargo test`. I ran only the crates the brief names.

## For the reviewer

- The grid shows that "no file at the recorded path" occurs right after successful builds under several ordinary settings. The third branch's rule should not read it as an edit. See the P1 section.
- The `repository-*` cells run `git` through `BoundedCommand`, the same pattern as `crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs`.
- Commit trailer (since round 1): `Co-Authored-By: Claude Opus 5.5`, the model this session runs on, as the coordinator asked.
- Report branch name: the session prompt said `claude/cloud-report/1473`, while the brief's table gives `claude/cloud-report/1473a` for this branch and keeps `…/1473` for the third. I used `claude/cloud-report/1473a`, so the third branch's session won't collide with this report.

## Round 1: the coordinator's review of `3e6f3ea7c` (same tree as `4160e96`)

1. **[P2] Mapped and moved checksums were never checked.** Fixed. A document is now matched to its source by file name. The test asserts that no two handed sources share one, and the full recorded name is still pinned in the row. The checksum is compared with the bytes the source held right after the build, whether or not the recorded path exists, and what the recorded path names now (`names the source as built` / `names a file with other bytes` / `names no file`) is a separate column. Every source row in every cell now reads `… of the bytes built`, including every mapped and moved one. I chose matching by file name over a model of fsc's path mapping, so the harness carries no model of fsc's mapping. Mutation: flipping one bit of every SHA-256 hash the reader returns fails the grid (it was already caught on unmapped rows; the mapped and moved rows now show it too).
2. **[P2] `repository-ci-embed-untracked` duplicated `repository-ci`.** Right: SourceLink defaults `EmbedUntrackedSources` to true, and the fixture tracks every source. I dropped the cell and every mention of embedding (test docs, `boundaries.tsv` row, commit message), since the change doesn't need it.
3. **[P3] `fail_loud::probe_pdb_blob` didn't walk `document_checksum`.** Added, reported through `loud_pdb_err`. `fail_loud` pins no manifest, and it passes.

Reran on the new commit, all through `nix develop`: `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo clippy -p borzoi-assembly --lib -- -D warnings`, docs with `-D warnings` (borzoi-assembly and borzoi-oracle-harness with all features, borzoi-assembly without), `cargo test -p borzoi-oracle-harness --lib hostile::` (84 pass) and `cargo test -p borzoi-assembly` (592 unit, 494 integration). All pass. I did not rerun `cargo test -p borzoi` or the lsp sweeps: round 1 changed only `crates/assembly/tests/` and one `boundaries.tsv` row, and `borzoi` doesn't build those tests.
