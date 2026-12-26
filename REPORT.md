# 1473s: a library is left out when a saved source changed after its build

Part of #1473 (not a fix for all of it). A restart of
`claude/stale-libraries-are-left-out-1473`, on the coordinator's narrower claim.

- Branch: `claude/stale-saved-libraries-1473s`
- Commit: `d135eea6def91dc2403483c8aa2b3307ccc5239a`, one commit on `ddd1af713` (1473p, PR #2141).
- Started from the coordinator's copy `653a22550`. From it I took `debug_file.rs`,
  the sessions group, the two hostile censuses, the real-build group, and
  `built_from.rs` with its tests. I rewrote `built_from` and cut the rest down
  to the new rule.

## The claim and the rule

"A library is left out when one of its listed sources, as saved, changed after its build."

`built_from::changed_source(observer, dll, compiled)` gives the first source F
for which all four conditions hold:

1. F is in the `Compile`/`CompileBefore`/`CompileAfter` list of the evaluation
   that found the output. `None` (no evidence) if `items_uncertain` is set or
   the project is rejected.
2. An absolute path recorded in the DLL's own debug file names F, after
   canonicalising its directory. Embedded, or a sidecar whose id matches.
   That path's checksum is not of F's contents.
3. No checksum the build recorded, under any path, is of F's contents. This
   covers a path-map chain, or a target that substitutes a source and maps it
   back.
4. F's mtime is later than the DLL's.

The one assumption, stated in the module doc: "a build leaves its sources as it
compiled them."

When a source has changed, `fsharp_project_ref_outcome` grades the reference
`ReferenceOutcome::NotBuilt` and logs a `log_warn!` naming the reference, the
source and the build. The list is `FsharpRefTarget::compiled`, filled from the
graph node (`NodeResult::Resolved`/`ProjectNode` gain `compiled`). There is no
map keyed by path.

The `NotBuilt` sentences are widened:
- The note now reads "…beside that project, or one of its sources has been
  saved with other contents since that output was built".
- The shortfall now reads "(usually because it hasn't been built, or not since
  that edit)".

### Removed, per the brief

- `remaps_no_path`.
- All buffer handling: `BufferMemo`, freshness over buffers, `asked_buffers`,
  the `docs` parameters.
- `LibraryBuilds`, the per-library checks, `same_libraries_left_out`.
- `OutOfDateLibrary`, the hover list, `served_out_of_date`.
- The separate reason and shortfall.

None of these is in the diff.

## Where I think the review was wrong

Nowhere did I find it wrong. Some findings sit beside it:

1. **The reads join the resolution read set as `Stamp` reads.** They are
   whole-file reads (`observed::read_stamped_whole`) of the DLL and of each
   recorded source the check reaches. `observed::stat` counts a stat but
   records nothing in the read set: with it, a long-lived server missed a
   source that appeared. I considered `read_prefix`, which records a content
   digest. The read checker answers a `Prefix` read by reading the file again
   in every generation that confirms the env, which breaks "one stat per
   recorded source". A `Stamp` read is confirmed by its stamp.
2. **The checker confirms a `Stamp` read by its digest once an event has
   doubted it** (`read_checks` module doc). So a source whose bytes already
   differ from the build, but whose mtime is not later than the DLL's, and
   which is then touched (new mtime, same bytes), keeps the long-lived server
   serving the library. A fresh server would leave it out.
   - This needs a file edited with an old time and later touched, which is
     the case the README already says isn't seen.
   - Touching the DLL is the conservative direction (left out until the next
     edit or rebuild).
   - I did not fix it. Fixing it means a read whose answer is the time, which
     the checker does not have.
3. **The generic env read-set sweep cannot hold `Stamp` reads**
   (`env_read_set_soundness::check`). Every restore moves a stamp, even with
   the same bytes, and a racy re-read records a new one.
   - Both `the_env_resolution_read_set_is_sound` and
     `the_generator_reaches_every_reference_kind_and_moves_the_resolution`
     failed on the first full run.
   - `check` now drops `Stamp` reads from the compared read set, as
     `check_confirmed` already did. It asserts that every dropped read is one
     of the sibling DLLs the resolution returned, so nothing else can hide
     there.
   - The build reads are held directly by
     `a_library_build_read_is_in_the_env_read_set`, which perturbs the
     source, the debug file and the DLL, and requires a stale read wherever
     the outcome moves.
   - **A reviewer should decide whether this is acceptable.** It narrows the
     generic sweep only by reads it never had before this change.

## Cost

Measured in the sessions fixture (F# only) with temporary `eprintln!`s,
removed afterwards (`git diff --stat` shows no change):

| Generation | resolutions | resolved_again | envs built | validation opens | stats | listings | canonicalizations | evaluations |
|---|---|---|---|---|---|---|---|---|
| a save to the library's source | 1 | 1 | 0 | 3 | 40 | – | 5 | 1 |
| the next quiet one | 0 | 0 | 0 | 6 | 75 | 5 | 7 | – |

- A quiet generation reads no build. The build reads are confirmed by stamp.
- A further save to the source that left the library out resolves once more
  (1, 1, built 0).
- A save to another source of a library already left out resolves nothing.
  The check stopped at the first changed source and never read the other.
  Undoing the first edit resolves again (0, 1, 1).

**C# references:** I read this from the code and did not measure it.
Resolving again calls `resolve_reference_dlls`, which asks the C# sidecar for
every C# reference. Its cache is content-addressed, so the build itself is
cached, but there is a round trip. **So every save to a referenced F#
library's recorded source costs each consumer that also has C# references a
sidecar round trip.** The per-library checks that were removed avoided this.
They could come back as a separate change if it matters.

## Tests

- **`stale_reference_answers`:**
  - `KNOWN_WRONG` keeps only the 21 unsaved-edit rows.
  - `is_stale_for` is limited to `SavedEdit` and `SavedEditNewServer`.
  - The manifest moved 54 lines, all in those two states, all to `declined`:
    - 42 were `WRONG` (definitions and value hovers into Lib, Deep and
      Screened).
    - 12 were `same`: module-name hovers (`Answers.`, `DeepAnswers.`,
      `ScreenedAnswers.`) that were right and now decline, since the whole
      library is left out.
  - The unsaved state is as wrong as before. Nothing else moved.
- **`unbuilt_reference_answers`:** 15 lines moved. All are explanation texts
  that carry the widened `NotBuilt` sentence. Every verdict is still
  `declined`.
- **`stale_reference_real_builds`** (real `dotnet`), 21 cells:
  - The 12 settings, plus four new ones:
    - `other-flags-chain`: `--pathmap` through `OtherFlags`.
    - `substituted-source`: a target writes `obj/.../sub/Test.fs`, swaps the
      Compile item, and maps it back.
    - `linked-projects`: `LibTwo/LibTwo.fsproj` is a file symlink to
      `Lib/Lib.fsproj`, with its own sources. A directory symlink to the same
      project collides in `obj` at restore
      (`Lib.fsproj.nuget.g.props already exists`).
    - `rewritten-under-a-chain` / `-swap`: same bytes, new mtime.
  - Plus `edited`, `edited-under-a-path-map`, `edited-under-other-flags` and
    `edited-under-linked-projects`.
  - Expected: no library is left out after a build, and an edited one is
    `NotBuilt`.
- **`stale_reference_sessions`** (cut down, no buffers):
  - Steps are Write, Delete, Rebuild, DeleteDebugFile and Ask, against a
    fresh server and a model.
  - The census of `hostile::fs::Change` covers same-stamp
    rewrite/resize/replace, appears and disappears.
  - `expected_after` changed: a DLL that appears is served, because its mtime
    is newer than the edit.
  - `rebuild` sets the DLL's mtime to now − 10 s. File mtimes here are
    coarse, and a save in the same tick would otherwise not be "later".
- **`built_from` unit and property tests:**
  - The property test holds the rule to a naive `std` model over the file
    states (same, edited, another's sources, deleted, directory gone,
    directory now a file, unreadable), an earlier or later mtime, the listing
    variants, and the `built_from_names` hostile census.
  - The unit tests cover:
    - a rewrite with the same bytes, or with an old time, is no change;
    - a file the library does not compile is no evidence;
    - a recorded path that names nothing is no evidence;
    - a foreign debug file is no evidence;
    - bytes the build recorded under any path are no change;
    - a source reached through a link is the item it names.
- **README:** says that answers come from the last build and that a saved
  change leaves the library out. It also says what goes unseen: a same-bytes
  rewrite, an edit with an old time, an unsaved edit, and added, removed or
  renamed sources.
- **Docs:** a new follow-up section in `docs/incremental-lsp-plan.md`, and
  `ReferenceOutcome::NotBuilt`, `OutputLocation`, `ReferenceShortfall::NotBuilt`.
- **`boundaries.tsv`:** the real-builds row lists the new cells.

## Mutations

| Mutation | Caught by |
|---|---|
| M4: condition 4 (mtime) removed | `stale_reference_real_builds`: `substituted-source` wrongly left out |
| M3: condition 3 (any recorded checksum) removed | `stale_reference_real_builds`: `rewritten-under-a-chain`, `rewritten-under-a-swap`; `built_from::tests::bytes_the_build_recorded_under_any_path_are_no_change`; the property test |

## Commands

Everything ran through `nix develop --command` with
`CARGO_TARGET_DIR=/home/user/borzoi-b3/target`, and tests ran under
`setpriv --bounding-set=-dac_override,-dac_read_search`. This worktree has its
own target directory because Cargo hashes members by relative path: a target
directory shared with another checkout ran the other branch's test binary
during 1473p's gate.

| Command | Result |
|---|---|
| `cargo test -p borzoi --lib built_from` | pass (9) |
| `cargo test -p borzoi --lib definition_availability` | pass (19) |
| `cargo test -p borzoi --test all stale_reference_sessions:: env_read_set_soundness::` (during development) | pass, after fixing `stat` → `read_stamped_whole` and the expectations above |
| `cargo test -p borzoi --test all stale_reference_real_builds::` | pass (21 cells); mutations as above |
| `BORZOI_UPDATE_MANIFESTS=1 … stale_reference_answers::` | regenerated; movement as above |
| `cargo fmt --all` | clean |
| `cargo clippy --workspace --all-targets` | **warned first**: `disallowed_methods` in new tests (`std::fs` instead of `host_fs`), and one `single_element_loop`. Fixed (an inline `host_fs::open_with`/`metadata`, `common::host_fs::{set_modified, read, read_dir}`); then clean |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-assembly --no-deps --document-private-items` | pass |
| `cargo test --workspace` (1st) | **failed: no space left on device.** Freed by deleting `target/debug/incremental`, `target/doc` and the main checkout's `target` |
| `cargo test --workspace` (2nd) | **3 failed** in `borzoi`: the two env sweeps (finding 3) and `unbuilt_reference_answers` (the manifest move above). Cargo stopped after that binary |
| `cargo test -p borzoi --test all env_read_set_soundness::` after the fix | pass (9) |
| `BORZOI_UPDATE_MANIFESTS=1 … unbuilt_reference_answers::` | regenerated; 15 texts |
| `cargo test --workspace --no-fail-fast` | pass: 50 binaries, 13881 passed, 0 failed, 238 ignored |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass |
| `bash tools/ci/project-corpus-gate.sh` | pass, every step (run inside `nix develop`, not outside it as AGENTS.md says, per the brief) |

## Not checked

- macOS.
- C# references: the sidecar cost above is argued from the code, not measured.
- The hover itself no longer names the changed source; only the log does.
- I did not re-check the hostile censuses' manifests other than through the
  workspace run, which passed.

## For the reviewer

- Finding 3 (the sweep narrowing) and finding 2 (touch after an old-time
  edit).
- The 12 module-name hovers that decline under a saved edit: the price of
  leaving the whole library out.
- `evaluated_compiled` (`workspace.rs`) gates on `items_uncertain` and
  `rejection`. It lists `Compile`, `CompileBefore` and `CompileAfter`
  includes.
