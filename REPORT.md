# Report: #1473 — leave out a library whose sources changed since its build

Branch: `claude/stale-libraries-are-left-out-1473`
Commit: `5a8166c`, one commit on `cbc15a2` (the narrowed 1473p). Round 1 was first verified as `39d527a` on 1473b round 3, then rebuilt on 1473p., as the coordinator asked. It is not rebased onto today's `main`: the coordinator said it does that.

Ported: `15ba2016a`, `9b668fccc`, `d96dbc4af` and `1abeb568f`, squashed and reworked to the rule the coordinator set (option (a) of the 1473b report). Credit: `Co-Authored-By: Claude Opus 5.5`, the model this session runs on.

## The rule, and what was deleted for it

A library is out of date only if one of its sources is all of these:
1. a `Compile` item of its current evaluation;
2. recorded by the served DLL's own debug file under a path that names that same file;
3. different now, on disk or in the open buffer, from the recorded checksum.

Anything else is no evidence.

From the overnight version this removes:
- the `in_project` guard;
- the ancestor real-path walk;
- "absent means changed";
- the whole of `9b668fccc` (the `AssemblyInfo.fs` informational-version exception and its property tests).

The generated files under `obj` are no `Compile` item of the evaluation, so they need no exception. A path that names nothing is no evidence, so the review's P2 (`NotADirectory` read as unchanged) has nothing left to be wrong about: it is no evidence, like a missing file. The night's own second look (a source deleted with its folder, or the folder renamed) is the same case.

The settled points:
1. **Which evaluation.** The graph's own node (`ProjectNode::compiled`), filled at every `NodeResult::Resolved` site from the same evaluation as `output_name`, and `None` wherever `output_name` is `None`. That is the evaluation under the TFM whose output is located, under the graph's globals, `Configuration=BUILD_CONFIGURATION` among them. The node is not evaluated again. The gate on the list is `items_uncertain || rejection.is_some()`, the signal `Workspace::membership` uses, plus the trust skill's entry 12 (a rejected project's `items` keep the walk's values).
2. **Cost.** Each library keeps its own checks.
   - A generation re-reads only a library whose checks moved, and charges that read to the generation's env validation counts (`Workspace::count_env_reads`).
   - Reads made while building or keeping an env go into the env-resolution event's counts. That is the review's third finding.
   - A buffer is hashed once per `Arc` (`BufferMemo`).
   - `EnvCounts` gains `library_builds_read` and `library_buffers_hashed`, which the generation event carries.
   - `an_unchanged_library_costs_one_stat_per_recorded_source` holds it: an unchanged generation, with a buffer open, reads no build and hashes no buffer. Its opens are 0, and each further recorded source costs exactly one more `stat`. Getting there needed canonicalising each source's directory rather than the file; per-file canonicalisation measured 2 stats per source.
   - `a_buffer_is_hashed_once_per_text` holds the memo across generations.
3. **Properties.**
   - `stale_reference_real_builds` (new): 12 real-build cells over 1473a's settings plus an `edited` control. Straight after a successful build no library is out of date; the edited cell is.
   - `stale_reference_sessions`: the long-lived server equals a fresh one and the model over every script, and over every `hostile::fs::Change` to the source, the DLL and the debug file.
4. **What the user is told.**
   - The hover's `ReferencesOutOfDate` sentence says a referenced project has a source changed since the build whose output was found, that building it clears this, and that a deleted, renamed or added source is not noticed.
   - It then lists, for each library left out, "`<project>`: `<source>` has changed since `<dll>` was built." This needed `OutOfDateLibrary` on the cached env, the fold's `ResolvedPrefix` and `FileResolution`; the env entry keeps the list current when only which source changed first moves.
   - The log line names the project, the source and the build.
   - The README and `docs/incremental-lsp-plan.md` state the rule and what goes unseen.

## Conflicts and what changed on `main` since the overnight base

- `semantic.rs`: `main` dates read sets (`DatedReads`, `DatedObserver`) and bans `Observer::new` (#1768). The overnight `began` parameters went. Each library's build is read through `workspace.reads_begin()`, and its `DatedReads` feed `env_checks`.
- `definition_availability.rs`: `main` gained `OpenedOverUnread` and dropped `ShadowableByUnresolvedReferences`. I kept `main`'s variants and added `ReferencesOutOfDate` beside them, with a test arm in each table.
- `boundaries.tsv`: the census row now names `crates/lsp/src/built_from/tests.rs`, where the census is opened; a new row covers `stale_reference_real_builds`.
- The 1473b tests: I started from 1473b round 2 and reapplied the overnight branch-3 changes by hand, adapted to the narrowed rule. The model's deletion rule was already narrowed on 1473b, and the `renamed edit` state stays in `KNOWN_WRONG`.

## Review findings (the original five)

- **P1 (wrongly out of date straight after a build):** fixed by the rule. Shown with real builds: putting back the overnight rule (any recorded path; absent means changed) fails `stale_reference_real_builds` on 7 of its 12 non-control cells (`deterministic-source-paths`, all four path-map cells, and the two repository cells with source roots). With the rule, all pass.
- **P2 (`NotADirectory`):** no longer a fault. A directory replaced by a file is in `built_from`'s generated states (`FileState::DirectoryNowFile`) and its unit tests: no evidence. **Not done:** adding it to the shared hostile library as an `FsState` dimension. That would oblige the two other harnesses that draw `fs` (`nuget`'s `settings_diff`, `corpus-diff`'s `fcs_dump_boundary`). Worth an issue.
- **P2 (measurements):** fixed; see Cost above.
- **P2 (the C# test):** not in this series. Our own tests tell lost from stale by the input-DLL check (1473b round 1) and, here, by the hover naming each library left out.
- **P3 (unregistered grids):** done on 1473a and 1473b, plus a row for the new group here.

## Mutations (each reverted)

- **Ignore the `Compile` list** (match any recorded path): fails `built_from::a_changed_file_the_library_does_not_compile_is_no_evidence`, `built_from`'s property test, and `semantic::a_library_whose_source_changed_since_its_build_is_left_out`.
- **The overnight rule** (any recorded path; unreadable or absent means changed): fails `stale_reference_real_builds` on 7 cells.
- **Never re-read a library whose checks moved:** fails 9 of the 14 sessions tests, the change census test among them.

## Commands

Everything ran through `nix develop --command` with `CARGO_TARGET_DIR` shared with the main checkout, and tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on the final tree:

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly -p borzoi -p borzoi-oracle-harness` | **failed the first time**: two public doc comments linked private items (`real_path`, `ReferenceOutcome::OutOfDate`). Fixed; then pass. |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-assembly --no-deps --document-private-items` | pass |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | pass (84) |
| `cargo test -p borzoi-assembly --features test-support --lib debug_file` | pass (3) |
| `cargo test -p borzoi-assembly` | pass |
| `cargo test -p borzoi` | pass (1172 unit, 786 integration, 28 ignored) |
| `cargo test -p borzoi-corpus-diff` | pass (103 + 45) |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all stale_reference_answers::`, then without the variable | pass |

Every moved line of `stale_reference_answers.txt` was read:
- In each of the three edited states, the 9 definitions and 18 hovers into the edited libraries went from `WRONG` (or `same`, for the module hovers) to `declined`.
- The binder hovers `a` to `f` leave their type out.
- Every state gains the rows of App's new line `let g = System.String.Empty`.
- Nothing else moved.

## Not checked

- macOS.
- `tools/ci/project-corpus-gate.sh`. PROJECT_Everything ran through `nix develop --command` with `CARGO_TARGET_DIR` shared with the main checkout, and tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on the final tree:

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly -p borzoi -p borzoi-oracle-harness` | **failed the first time**: two public doc comments linked private items (`real_path`, `ReferenceOutcome::OutOfDate`). Fixed; then pass. |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-assembly --no-deps --document-private-items` | pass |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | pass (84) |
| `cargo test -p borzoi-assembly --features test-support --lib debug_file` | pass (3) |
| `cargo test -p borzoi-assembly` | pass |
| `cargo test -p borzoi` | pass (1172 unit, 786 integration, 28 ignored) |
| `cargo test -p borzoi-corpus-diff` | pass (103 + 45) |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all stale_reference_answers::`, then without the variable | pass |

Every moved line of `stale_reference_answers.txt` was read:
- In each of the three edited states, the 9 definitions and 18 hovers into the edited libraries went from `WRONG` (or `same`, for the module hovers) to `declined`.
- The binder hovers `a` to `f` leave their type out.
- Every state gains the rows of App's new line `let g = System.String.Empty`.
- Nothing else moved.
- The real-build test runs its fixtures under the shared `target/tmp`, which here lies inside the borzoi repository. So its non-repository cells build inside a parent git repository, and their SourceLink sees it. The property held there; a fixture outside any repository is the `repository`-less case 1473a's grid covers.

## For the reviewer

- **What goes unseen**, and is now written down in `ReferenceOutcome::Resolved`'s doc, the README and the hover:
  - a deleted, renamed or added source;
  - a build whose recorded paths name nothing here;
  - an uncertain `Compile` list;
  - an unsaved edit to a non-UTF-8 file;
  - a source spelt through a link to the file itself on one side only.
- `env_input_dlls` (1473b) stays gated on `test-support`.

## Round 1: the coordinator's review of `ecabe4570` (same tree as `cda03d8`)

Rebased onto 1473b round 3 (`b940e8f`). That dropped the `renamed edit` state here too, so `KNOWN_WRONG` is gone: the answers test asserts no row is `WRONG`, and says that a rename goes unseen, pinned in `stale_reference_sessions`.

1. **[P2] A recorded path naming an item doesn't prove the checksum is that item's.** Reproduced with real builds. Two cells were added to `stale_reference_real_builds`, with `A/Test.fs` and `B/Test.fs` in Lib: `path-map-chain` (`A` to `B`, `B` to `/_/src`) and `path-map-swap` (`A` to `B`, `B` to `A`). Without the fix, both are out of date straight after a successful build, as is `edited-under-a-path-map` (mutation M1 below).

   The fix is a condition on the evaluation, `workspace::remaps_no_path`, folded into `evaluated_compiled`, so the node's list is `None` wherever it fails. The condition holds when all of these are certain:
   - `PathMap` reads as certainly empty (`Unset`, or a trusted empty value);
   - `DeterministicSourcePaths` reads as certainly not `true` (`Unset`, or a trusted value other than `true` without regard to case, as the SDK's condition compares it);
   - there is no hidden content and no SDK file imported from outside the SDK;
   - no document outside the SDK, and no workload manifest, writes `PathMap` or `DeterministicSourcePaths` in a target, defines `CoreCompile`, or registers `Fsc`.

   What else can set fsc's `--pathmap`: per `borzoi_msbuild::fsc`'s register, the SDK hands fsc `PathMap="$(PathMap)"`. Its only build-time writes to `PathMap` are `_SetPathMapFromSourceRoots` in `Microsoft.FSharp.NetSdk.targets` and in Roslyn's `Microsoft.Managed.Core.targets`, both under `'$(DeterministicSourcePaths)' == 'true'`. A package's targets, or the project's own, could add another write at build time, or replace the compile target or task. The foreign-definitions checks treat those as unseen, as an uncertain list is treated.

   On a real SDK project both properties read as certain. The `edited` cell and the answers test's edited states are still left out, so the condition does not decline everything.

   The rule's one assumption is stated in `built_from`'s module doc: the build being judged was made with the properties the library's evaluation reads now. A new cell, `edited-under-a-path-map`, pins the decline: a source edited after a build that maps paths is no evidence, so Lib is served.
2. **[P2] A reused fold carried the old explanation.** On a cache hit, `resolved_prefix_and_env_watched`'s fast path now takes the out-of-date list from the confirmed env's entry (`served_out_of_date`) and updates the stored fold with it. New test: `a_served_fold_names_the_source_that_has_changed_now` edits `Lib.fs`, asks, edits `Other.fs`, puts `Lib.fs` back, and asks again. Mutation M2, which leaves the refresh out, fails it: the long-lived server named `Lib.fs` where a fresh one names `Other.fs`.

   **The same thing elsewhere.** I went through what a cached answer carries that this change makes depend on more than its key:
   - `CachedAssemblyEnv`: its `dlls`, `shortfall` and input set move only with the set of libraries left out, which is a moved resolution that resolves again. Its `out_of_date` is refreshed in `confirmed_env` and in `keep_if_resolved_alike`.
   - `ResolvedPrefix`: fixed here.
   - `FileResolution`: built from the prefix on each request.
   - `InferredPrefix`: built from the prefix the fast path just returned.
   - `CachedInference` (keyed by the env's `Arc`) and `PrevFold`: carry no out-of-date list.
   - `pdb_images`: keyed by the DLL's stamp, unaffected.
   - The `&Workspace` entry points (`env_reference_*_for_project`): read the entry, which the confirmation keeps current.

   I found nothing else.
3. **[P2] `BufferMemo` kept every text.** It now holds one verdict per path: the checksum, a `Weak` to the buffer judged, and the verdict. A `Weak` keeps its allocation, so no later buffer can share the address. Each hash drops the verdicts whose buffer is gone, so the memo holds no text, and no more verdicts than there are paths whose buffers are still alive.
   - `built_from::tests::the_memo_holds_only_live_buffers`: 50 rounds of new texts over 4 paths stay at most 4, and once every buffer but one is gone the next hash leaves 1.
   - `stale_reference_sessions::many_edits_and_rebuilds_keep_one_buffer_verdict`: 30 edits and 10 rebuilds through a server keep at most 1 verdict, read through a new `test-support` accessor, `SemanticState::library_buffer_verdicts`.

   Mutation M3 (a key per hash, never dropped) fails both.
4. **[P3] The soundness test's perturbations all started from a matching source.** Each now runs from the source as built and again from it edited. From the edited state, a deleted source, another build's debug file, a deleted debug file and a DLL naming another debug file each serve the library again. The test requires each of those to leave a read of the env's read set stale, and pins which perturbations move the env. Mutation M4b (the debug file read through a throwaway observer, so it is not in the read set) fails it, on the edited starting point only.

### Mutations (round 1, each reverted)

- **M1** (the no-remap condition disabled): `stale_reference_real_builds` fails on `path-map-chain`, `path-map-swap` and `edited-under-a-path-map`.
- **M2** (no refresh of a cached fold's list): `a_served_fold_names_the_source_that_has_changed_now` fails.
- **M3** (memo entries never dropped): `the_memo_holds_only_live_buffers` and `many_edits_and_rebuilds_keep_one_buffer_verdict` fail.
- **M4** (every library read left out of the env's read set): the soundness test fails on its first check.
- **M4b** (only the debug file's read left out): the soundness test fails on "the debug file another build's, from the source edited".

### Commands (round 1)

All on `39d527a`, through `nix develop`, with tests under `setpriv`. All passed:
- fmt;
- workspace clippy;
- featureless borzoi-assembly clippy;
- docs with and without features;
- `hostile::` (84);
- `cargo test -p borzoi-assembly`;
- `cargo test -p borzoi` (1174 unit + 788 integration);
- `cargo test -p borzoi-corpus-diff`;
- `corpus-sweeps.sh lsp`.

One failure along the way: the first run of the round failed clippy (`cloned_ref_to_slice_refs` in the new sessions test). I fixed it and reran everything. `BORZOI_UPDATE_MANIFESTS=1` was used for the answers manifest. Every moved line is in the edited states (wrong to declined, binder types left out) or a new `g` row, as in round 0.

### The coordinator's buffer rule

Where a buffer is open over a source, its text decides, whatever is on disk under it. That holds in `freshness`. Where the file under the buffer is not UTF-8, the buffer cannot be held to a checksum of the file's bytes, so that source is no evidence. Before, the disk decided there; now the buffer decides, and it cannot be judged.

The rule is stated in `built_from`'s docs, in `ReferenceOutcome::Resolved`, in the README, in the plan doc, in the hover sentence ("its open buffer, where one is open, whatever is saved under it; else the file") and in the commit message. `an_open_buffer_decides_whatever_is_on_disk` holds both directions: a file edited under a buffer of the bytes built is unchanged, and a file as built under an edited buffer has changed. The property test's model follows the same rule.

## Rebased onto the narrowed 1473p (the restart of 1473b)

What moved into this change from 1473b, as the coordinator asked, taken from its round-7 copy (`41fa87b9f`):
- `stale_reference_sessions.rs`, with its census manifest (`hostile/stale_reference_change.txt`), `mod` line and `boundaries.tsv` row (`draws stale_reference_change=change`);
- `crates/assembly/src/test_support/debug_file.rs` and its module line;
- `SemanticState::env_input_dlls`.

This change's own diff then went on top with a three-way apply. What I resolved:
- `stale_reference_sessions`: rounds 4 to 7's version, plus this change's cases and model. The coordinator's `build_id_of` is renamed to this change's `build_id`.
- `stale_reference_answers`: fitted to 1473p's finished answers. The hover over `System.String` is checked through `Hovered::Explains`, whose text is escaped and spells the root `<root>`, so the named lines are built that way.
- `boundaries.tsv`: the answers row is 1473p's; the real-build row stays.
- The answers manifest was regenerated. Against 1473p's, the three edited states' 27 rows each go from wrong or same to declined, the binder hovers leave their type out, and each state gains the new `g` line's rows. The edited states' `String` hover rows now hold the out-of-date explanation and name the libraries, so the hover text is pinned too.
- `RenamedEdit`: already gone here (this change had no `KNOWN_WRONG` since its rebase onto 1473b round 3).

**The reviewer's claim about `SameStampResize` is right.** Run on the rebased change, `every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it` failed:

> Source Some(SameStampResize): a fresh server answered Ask { shortfall: None, lib_served: true }, not Ask { shortfall: Some(OutOfDate), lib_served: false }

Since the coordinator's round 5, the resize case starts from a longer edit and returns the source to the bytes built. The table now serves every same-stamp change to the source, and passes.

### Commands on `5a8166c`

Branch 3 builds into its own target directory now. A shared one let the two checkouts' test binaries replace each other: they hash alike, by path relative to the workspace root.

All passed, through `nix develop` with tests under `setpriv`:
- fmt;
- workspace clippy;
- featureless borzoi-assembly clippy;
- docs with and without features;
- `hostile::`;
- `cargo test -p borzoi-assembly --features test-support --lib debug_file`;
- `cargo test -p borzoi-assembly`;
- `cargo test -p borzoi` (1174 unit, 789 integration);
- `cargo test -p borzoi-corpus-diff`;
- `corpus-sweeps.sh lsp`.

One flake, reported plainly: `an_unchanged_library_costs_one_stat_per_recorded_source` failed once (`[(0, 17), (0, 79), (0, 80)]`) while another `cargo test` process ran at the same time. It passed twice alone and in the full gate. Its guard holds the fixture's ancestors still against threads in its own process, not against another process making directories in the same temporary directory. A CI job runs one test process, so this should not show there, but the guard's reach is worth knowing.

### The whole-project gate

I ran `bash tools/ci/project-corpus-gate.sh` (every step, outside `nix develop`, materialising the pinned corpus under a temporary cache) on `5a8166c`. It exited 0, and every step's tests pass: resolution, corpus-diff tests, assembly projection, existence index, restore graph, restore cone, xml-doc source and project load. No corpus manifest moved.
