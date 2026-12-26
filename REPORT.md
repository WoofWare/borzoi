# Report: #1473p — the narrowed test: what a consumer is served after its F# library is edited

Branch: `claude/stale-library-answers-pinned-1473p`
Commit: `cbc15a2`, one commit on `origin/main` (`5041286`, with 1473a merged). Credit: `Co-Authored-By: Claude Opus 5.5`.

This is a restart. It restarts `claude/stale-library-answers-pinned-1473b`, after seven review rounds that each found something, with the narrower claim an independent design review named:

> hover and go-to-definition in a consumer, in these seven states, are exactly these rows.

## What it holds, and what moved out

Started from the coordinator's copy of 1473b round 7 (`41fa87b9f`).
- **Kept:** `crates/lsp/tests/all/stale_reference_answers.rs`, its manifest, its `mod` line, and its `boundaries.tsv` row. The row is reworded: it no longer cites the sessions census, and says instead that no file changes between the states but by the edits and builds the table names.
- **Moved out, to the main 1473 change:**
  - `stale_reference_sessions.rs`, with its census manifest, `mod` line and `boundaries.tsv` row;
  - `crates/assembly/src/test_support/debug_file.rs` and its module line;
  - `SemanticState::env_input_dlls`.

  On `main`'s behaviour nearly all of the sessions group's assertions cannot fail; in the main change they can. So this branch changes no product code and nothing in `borzoi-assembly`.

## The three changes to the kept test

1. **`read_consumers` returns finished values.** Each answer is an `Answer { hover: Hovered, definition: Option<String> }`:
   - the definition as `definition_place` makes it (file name, whole range, and the text of its first line), read when the state is asked;
   - the hover as `Silent`, `Explains(range and text)` or `Describes(range, text)`.

   `Location` no longer reaches grading, so grading reads nothing from disk. That was round 7's finding: a definition was graded by reading the file after later states had changed it.
2. **An explanation is kept apart from saying nothing.**
   - `Said` gains `Explained`. A hover that explains why there is no definition is shown as `explains <range> <text>`, escaped, with the fixture's temporary root (as given, and as its real path) spelt `<root>`.
   - A row is emitted wherever either side says anything, so a pair of explanations, which grades `neither`, is still a row, and a wrong explanation moves one.
   - The verdicts are unchanged: an explanation commits to nothing, so it declines where the reference commits.
3. **`SavedEdit` repeated `UnsavedEdit`.** Its buffers were still open. It now closes the buffers `UnsavedEdit` opened (`close_sources`) before saving the edit, so the disk alone holds it, and its doc comment says so. No row moved for this: the saved edit is served the same stale answers, from the disk now rather than the buffers.

## Manifest movement

`BORZOI_UPDATE_MANIFESTS=1`, then without. Against the coordinator's round-7 manifest, 14 rows were added and none removed or changed. In every state, for each consumer, the hover over the module's own name (`App`, `App2`) explains, with the "recorded no resolution" sentence, a `neither` row with the text in it. Nothing else moved.

## Commands

Everything ran through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on `cbc15a2`:

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly -p borzoi -p borzoi-oracle-harness`, and borzoi-assembly without features | pass |
| `cargo test -p borzoi-oracle-harness --lib hostile::` | pass (84) |
| `cargo test -p borzoi` | **first run failed, not because of this branch**; rerun alone: pass (1161 unit, 772 integration) |
| `bash tools/ci/corpus-sweeps.sh lsp` | pass (rerun alone, for the same reason) |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all stale_reference_answers::`, then without | pass |

The first `cargo test -p borzoi` failed in `stale_reference_sessions` and `a_library_edited_since_its_build_answers_nothing`, tests this branch does not have. I was building the main change in a worktree with the same `CARGO_TARGET_DIR`. Cargo hashes a workspace member by its path relative to the workspace root, so the two checkouts wrote the same artifacts, and the main change's test binary replaced this one's before it ran. The rerun, with nothing else building, passes with this branch's own counts. The two checkouts now build into separate target directories.

## Not checked

- macOS.
- `CARGO_TARGET_DIR` outside the checkout. Here the fixture lies inside the repository; `EmbedAllSources` makes that not matter for the definitions.

## On the reviewer's claims about the main change

The main change is being rebased onto this branch. As asked, I ran the claim that its sessions table expects a source left out after `SameStampResize`, though since round 5 that case returns to the recorded bytes. **The claim is right.** On the rebased main change, `every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it` failed with:

> Source Some(SameStampResize): a fresh server answered Ask { shortfall: None, lib_served: true }, not Ask { shortfall: Some(OutOfDate), lib_served: false }

The table there now has every same-stamp change to the source served. That is in the main change's report.

The removed `RenamedEdit` state: the main change already had no `KNOWN_WRONG` (its rows were exactly those, and it was dropped when the main change was rebased onto 1473b round 3), so it asserts no row is `WRONG`.
