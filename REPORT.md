# Report: #1473b — pin what a consumer is served after its library is edited (tests only)

Branch: `claude/stale-library-answers-pinned-1473b`
Commit: `b940e8f`, one commit on `a74bc1566` (the reviewed 1473a), as the coordinator asked. It is not rebased onto today's `main` (`0a2ebf7`): the coordinator said it does that.

Ported: `aa8132503` (`stale_reference_answers`) and `28328dc55` (`stale_reference_sessions`), squashed, with the changes below. Credit line: `Co-Authored-By: Claude Opus 5.5` (the model this session runs on).

## Conflicts, and what no longer fit

The cherry-picks applied cleanly, but `28328dc55` could not stand before the third branch:

- It imports `borzoi::built_from::{read_build, freshness}` (from `15ba2016a`) in one fixture assertion. That assertion also calls a bare `Observer::new()`, which `crates/lsp/clippy.toml` now bans (#1768). I removed the two `built_from` checks from `the_fixture_tells_a_left_out_library_from_a_served_one`, which keeps its two env-shortfall checks. The `built_from` checks belong on the third branch, which adds `built_from`. I also removed the `Fixture::lib_dir` field that only they read.
- It needs `borzoi_assembly::test_support::debug_file`, which `15ba2016a` also adds. That writer is test support, so I brought it into this commit unchanged, along with its three unit tests.

## Changes for the coordinator's rule

The rule: a library is out of date only if a recorded path names a file that exists and whose bytes (or the open buffer's) differ.

- **`stale_reference_sessions`'s model:** a `Lib.fs` that is no longer on disk is no evidence, even with an edited buffer open over it.
- **`stale_reference_answers` gains a state, `renamed edit`.** Each edited library's sources are renamed and hold the edit, and the project compiles them under their new names. The state is read by a new server and then put back. It is wrong at exactly the 21 places the other edited states are wrong. Those 21 rows are added to `KNOWN_WRONG`, with a note that they stay wrong once a changed library is left out: a rename (or deletion) goes unseen. The state is not exempt from the "must answer where the reference answers" check, so it must keep being served.

## Review findings

- **P3:** added a `boundaries.tsv` row for `stale_reference_answers`. `28328dc55` already had one for `stale_reference_sessions`. The `csharp_ref_assembly_env_e2e` grid is not in this series.
- **P4 analogue, and the coordinator's audit question.** For each thing the tests claim to vary, does the pinned output change, and would a wrong answer fail?
  - **`stale_reference_sessions`: one gap, fixed.** While `LEFT_OUT_WHEN_CHANGED = false`, the generated scripts check only that the server never leaves Lib out (`wanted = model && false`). The model's answer was checked only by the two fixed tests, which cover open, change, undo, close and write. Delete, rebuild and debug-file deletion were unchecked. A new fixed table, `each_step_moves_the_model_as_the_rule_says` (14 rows, one script per kind of step, including the narrowed deletion rule), pins the model's answer after each kind of step. Removing the model's deletion guard fails it on `deleted: [Delete, Ask]`. The generated scripts still vary event, rebuild and debug-file steps with no effect on today's pinned output. That is inherent to pinning a server that never leaves Lib out, and it becomes live when the third branch flips the constant.
  - **`stale_reference_answers`: no gap found.**
    - The manifest pins every row of every state, so any movement fails it.
    - `KNOWN_WRONG` is compared for equality.
    - `App2`/`Other` and the built, new-commit, undone, renamed and rebuilt states must answer wherever their reference answers.
    - Its edits change types (`int` to `string`), so a stale answer differs from the reference.
    - It cannot tell "reference lost" from "stale" in the three edited states that may decline (unsaved, saved, and saved for a new server). The manifest still pins each of their rows' text, so either kind of movement shows.
    - Today, `new commit` answers exactly as `built`. It is there for the third branch's question about generated files (below).

## Commands and results

Everything ran through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on `3fb81dc`:

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **failed the first time** (`Fixture::lib_dir` never read, after removing the `built_from` checks). Fixed; then pass. |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly -p borzoi -p borzoi-oracle-harness` | pass |
| the same without features, for borzoi-assembly | pass |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | pass (84) |
| `cargo test -p borzoi-assembly --features test-support --lib debug_file` | pass (3) |
| `cargo test -p borzoi-assembly` | pass (595 unit, 494 integration) |
| `cargo test -p borzoi` | pass (1161 unit; 776 integration, 28 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all stale_reference_answers::`, then without the variable | pass. The manifest grew by the 44 `renamed edit` rows (`App` and `App2`), and no existing row moved. |

## Mutations

- Setting `LEFT_OUT_WHEN_CHANGED = true` fails 4 of the 5 sessions tests. The fixture test doesn't read it.
- Removing the model's deletion guard fails `each_step_moves_the_model_as_the_rule_says`.
- The answers test is held by its manifest and by `KNOWN_WRONG` equality: before I listed them, the `renamed edit` rows failed it as unlisted wrong rows.

## Not checked

- macOS.
- `tools/ci/project-corpus-gate.sh`: tests only, and nothing the LSP answers moves.

## The third branch (as of round 0; superseded)

My original instruction was to port one change (1473a). The coordinator asked for 1473b and 1473 too. I did 1473b. For 1473, the coordinator's rule replaces most of `15ba2016a` and `9b668fccc`:

- the `in_project` guard;
- the ancestor real-path walk;
- `Absent` meaning changed;
- the `AssemblyInfo.fs` informational-version exception.

CLAUDE.md asks me to stop for an independent design review before proposing a structural redesign. The coordinator's second point also leaves a design choice open: which recorded files that exist may rightly differ straight after a build. Here is what I know, for whoever decides:

- In 1473a's grid, every recorded path that exists straight after a successful build holds the bytes built, including the generated files under `obj`. So with the narrowed rule, the property "straight after a successful build, no cell is out of date except `edited`" holds on that grid. The third branch should still pin it with real builds in its own test.
- **Generated files under `obj`.** I have not found a sequence in which `obj/<Name>.AssemblyInfo.fs` changes while the DLL is not rebuilt. If `GenerateAssemblyInfo` rewrites it, `CoreCompile`'s inputs change and the DLL is rebuilt; a build that fails after rewriting it is a candidate. The overnight exception (only the informational version may differ) is tailored to that one file. Two more general options:
  - (a) evidence comes only from recorded paths that are `Compile` items of the library's current evaluation. That excludes `obj` files, files added by targets, and a mapped path that happens to exist here. It reads the evaluation, which `semantic.rs` already has for project references, but it is "other evidence" of a kind.
  - (b) ignore recorded paths under the project's intermediate output path. That is simpler, but `IntermediateOutputPath` can be customised.
- **A file rewritten by a target after `CoreCompile`.** Option (a) excludes it unless it is a static `Compile` item, and then the next build would compile the new bytes, so calling it out of date is right.
- **Line endings changed by git after a checkout.** The bytes differ from what was compiled, and `msbuild` would rebuild too, so a rebuild clears it. That is not the permanent false "out of date" P1 was about.
- **The two filesystem-measurement P2s** (`LibraryBuilds::read` and `read_again` discarding the observer's counts) are independent of the rule, and still owed in `semantic.rs`, which has changed a good deal on `main`.

Which of (a), (b) or the overnight exception should the third branch use? Or should it go to an independent design review first?

## Round 1: the coordinator's review of `9d11f96ea` (same tree as `3fb81dc`)

`50a6ef8` starts from the coordinator's signed copy. I dropped its second credit line (Opus 5.6), so the commit credits Opus 5.5 only.

1. **[P2] Definition rows depended on whether the fixture lies in a repository.** Fixed: every project's head sets `EmbedAllSources`. In this checkout `CARGO_TARGET_TMPDIR` lies inside the repository, and no row moved. Not checked: a run with `CARGO_TARGET_DIR` outside the checkout, the case the finding describes (it means a full rebuild).
2. **[P2] `None` didn't show Lib was in the env.** Fixed. Each ask now reads, beside the shortfall, whether Lib's DLL is among the references the served env was handed. That uses a new accessor gated on `test-support`: `SemanticState::env_input_dlls(&Arc<AssemblyEnv>)`, the cache entry's `EnvInputs` DLLs, found by `Arc::ptr_eq` with the env the request was served. The env's own list (`env_reference_dlls_for_project`) can't show it: it lists the DLLs the env kept, and it drops the fixture's native PE. `lib_left_out` now requires `(None, served)` or `(Some(NotBuilt), not served)` and panics on anything else. Mutation: making `resolve_reference_dlls` silently drop every F# reference's DLL fails `the_fixture_tells_a_left_out_library_from_a_served_one` with `Ask { shortfall: None, lib_served: false }`; before the fix that mutation passed.
3. **[P2] `definition_place` dropped the range end.** Fixed: definitions are pinned and compared by `start-end`. Every moved manifest line is the old line with the range end added. I checked that mechanically: stripping the ends leaves the old manifest exactly.
4. **[P3] `NumberOfRvaAndSizes` was 0.** Set to 16 in the test PE writer.

### What tells "lost" from "stale" in each assertion

**`stale_reference_sessions`**
- **Fixture test:** both the shortfall and the input-DLL check, in both directions.
- **Generated and fixed scripts:** every ask goes through `lib_left_out`, which panics on a Lib that is neither served with its DLL nor left out with a shortfall.
- **`each_step_moves_the_model_as_the_rule_says`:** compares through the same asks.

**`stale_reference_answers`**
- **Non-edited states (built, new commit, undone, renamed, rebuilt) and `App2` in every state:** these may not decline wherever the reference answers. A lost library declines, so it fails.
- **Edited states:** these may decline. Here today's answers are stale, which makes those rows `WRONG`. `KNOWN_WRONG` is compared for equality, so a lost library turns `WRONG` rows into declines and fails it.
- **Every state:** the manifest pins each row's text, so any change between declining and answering shows.
- **Limit:** in an edited state, nothing tells a library left out on purpose from one lost, beyond the pinned text. The third branch adds a check that the hover over `System.String` names each out-of-date library and the source that changed. That is the distinguishing evidence there.

### Commands (round 1, on the final tree)

All passed:
- `cargo fmt --check`;
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
- `cargo clippy -p borzoi-assembly --lib -- -D warnings`;
- docs with `-D warnings`, with features (borzoi-assembly, borzoi, borzoi-oracle-harness) and without (borzoi-assembly);
- `cargo test -p borzoi-oracle-harness --lib hostile::` (84);
- `cargo test -p borzoi-assembly --features test-support --lib debug_file` (3);
- `cargo test -p borzoi-assembly` (595 unit + 494 integration);
- `cargo test -p borzoi` (1161 unit + 776 integration);
- `bash tools/ci/corpus-sweeps.sh lsp`.

`BORZOI_UPDATE_MANIFESTS=1` was used once, for the range-end change; that is the only manifest movement.

## Round 2: the coordinator's review of `1e1a0cee6` (same tree as `50a6ef8`)

`6810653` starts from the coordinator's copy and keeps its second credit line, as asked.

1. **[P2] `stale_reference_sessions` changes files between requests, so `hostile::fs::Change` applies.** Fixed. The new test `every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it` works as follows:
   - It lays a `HostileFs` over the fixture's root.
   - For each of Lib's source, its DLL and its debug file, it makes each `Change` (no change first, as the control): a same-stamp rewrite, a same-stamp resize, a same-stamp replace by rename, appearing and disappearing.
   - Every case starts with `Lib.fs` holding an edit its build did not record. So a change to the DLL (another build's id) or to the debug file (another build's, or one recording the edit) moves what the build says, once something reads it.
   - Each change is made after the long-lived server has asked, waited out `STAMP_RACY_WINDOW`, and asked again, so the stamps' witnesses are taken and a same-stamp change is one a stamp-trusting cache would miss.
   - The long-lived server must answer as a fresh one does, and the fresh one as a table (`expected_after`) says.
   - The census is `stale_reference_change` (kind `change`), pinned in `crates/lsp/tests/manifests/hostile/stale_reference_change.txt`, and the row in `boundaries.tsv` is now `draws stale_reference_change=change`.
   - The answers row no longer cites `built_from.rs`.

   **On `main` today the long-lived server agrees with a fresh one in all 18 cases**, so there is no defect to pin. Here only the DLL disappearing moves the answer (to not built); nothing on this branch reads the debug file or the source. On the third branch the same test's table moves in most cases. Lib starts out of date there. A DLL or debug file of another build, a source written back to the recorded bytes, and a source or debug file that disappears all make it served. A DLL or debug file that appears makes it out of date again.
2. **[P3] PDB version string had no terminator.** It is now `PDB v1.0\0`, padded to 12 bytes.

### Commands (round 2)

The same set as round 1, on `6810653`, all passing:
- fmt;
- workspace clippy;
- featureless borzoi-assembly clippy;
- docs with and without features;
- `hostile::` (84);
- the debug-file unit tests (3);
- `cargo test -p borzoi-assembly` (595 + 494);
- `cargo test -p borzoi` (1161 + 777);
- `corpus-sweeps.sh lsp`.

The new test ran once with `BORZOI_UPDATE_MANIFESTS=1` to create its census manifest, and then without the variable.

## Round 3: the coordinator's review of `1dbb2aa32` (same tree as `6810653`)

`b940e8f` starts from the coordinator's copy and keeps both credit lines.

1. **[P2] `renamed edit` was compared with a rebuild under the old names.** The state is gone: its variant, its helpers (`renamed`, `rename_sources`, the `renamed_sources` switch), its 44 manifest rows and its 21 `KNOWN_WRONG` entries. That a rename goes unseen is said in `stale_reference_sessions`, on the `deleted` row of `each_step_moves_the_model_as_the_rule_says` (a rename is a deletion there: the build's record names a file that is gone). `boundaries.tsv`'s answers row no longer mentions renamed files.
2. **[P3] Hover rows dropped their range.** They now record `start-end` before the text, as definitions do. Checked mechanically: the old manifest without its `renamed edit` rows equals the new one with the hover ranges stripped.
3. **[P3] 18 waits of 2.2 s.** The change test now lays out and asks about every case first, waits out the racy window once, then confirms, changes and compares each. The whole group runs in about 100 s, against about 140 s before.

### Commands (round 3, on `b940e8f`)

All passed:
- fmt;
- workspace clippy;
- featureless borzoi-assembly clippy;
- docs with and without features;
- the debug-file unit tests (3);
- `cargo test -p borzoi-assembly`;
- `cargo test -p borzoi` (1161 + 777);
- `corpus-sweeps.sh lsp`;
- `hostile::` (84).

The `boundaries.tsv` row text was edited while the gate ran, so `hostile::` was rerun on the final tree and passed. `BORZOI_UPDATE_MANIFESTS=1` was used once, for the answers manifest, and every moved line was checked as above.
