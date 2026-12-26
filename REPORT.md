# Report: #1189c, a project reference's contribution declines where the walk's reading may be wrong

- **Commit:** `b673e2c` on `claude/reference-contribution-declines-1189c`, one commit on `origin/main` `64770f9`. Cut from `eb1822d`, with its credit lines kept.
- **The claim, from the independent review:** an exact answer is always `main`'s exact answer; everything else declines, and follows no more than `main` does.
- **1189b** is parked, as asked. **1189d** (`DisableTransitiveProjectReferences`) is the next change; see the end of this report.

## What changed from `eb1822d`

1. **`ReferenceOutputAssembly` read apart.** Where the common targets and NuGet's restore read it apart (`on`, `" true "`), both flows are now possible, since restore evaluates the project apart from the build. `on` gives the target's output alone, inexact, on an F# entry edge, and nothing, inexact, elsewhere; one step in, `on` had been an exact nothing. Probes A and A2 are now grid cells (`GRID_RESTORE_ONLY`), on both edges and both target kinds, and they decline soundly. Probe B, `$(Roa)` set under a restore-only condition, is the same mechanism through a property; it is not in the grid.
2. **Unmodelled P2P metadata** is answered as exactly nothing only where `main` does: where the common targets refuse the output. A blocking filter, or `on`, now leaves it `UNKNOWN`. This is pinned in `unmodelled_metadata_and_inert_item_types_answer_as_the_literal_reading`.
3. **The `DisableTransitiveProjectReferences` axis is out:** `TransitiveReferences`, `EdgeOwner`, `edge_owner`, its message, its tests and its grid dimension. `compile_edge_kind` takes `is_entry: bool` again.
4. **The property** `exact_answers_are_the_literal_readings_and_follow_no_more` holds the classifier to `main`'s classifier (`literal_compile_edge_kind`, copied into the test module), over 367,416 shapes. Exact implies equal, edges and exactness both, and no edge exceeds `main`'s. The shapes are padded, spaced and escaped `ReferenceOutputAssembly` spellings, asset lists that are empty, name nothing, are escaped or leave ASCII, seven `OutputItemType`s, unmodelled metadata or not, entry or not, and F# or C#. It passed on the first run.
5. **`OutputItemType`.** Real builds (SDK 10.0.401) of `Content`, `None` and `EmbeddedResource`, with and without `ReferenceOutputAssembly="false"`, leave `ReferencePath` as an absent one does: with the default, Lib and Deep; with `false`, neither. So they are inert by name, beside `Analyzer`. Every other value declines. All three are in the grid, crossed with everything else.
6. **One more change, from the comparison with `main`:** an escaped `ReferenceOutputAssembly` (`%2574rue`) is no longer read as unknown to NuGet. The round-1 grid showed restore reads that metadatum as evaluated, which agrees with `main`'s exact nothing, so declining it cost about 200 cells `main` answers right. The escape decline stays for the asset lists, which restore decodes again.
7. **The known gap is pinned.** "What flows through a project reference is wrong where NuGet's restore evaluates the project differently from the build" is named in the commit message. `a_restore_time_target_rewriting_a_reference_is_a_pinned_gap` holds probe G: a target before `_GenerateProjectRestoreGraphPerFramework` sets `ReferenceOutputAssembly="false"`. The build has Lib and not Deep; we fold Deep and call the env complete, as `main` does. It is one real build.

## The grid, `main` against 1189c

`edge_grid_matches_msbuild` covers six `ReferenceOutputAssembly` spellings × ten other metadata rows × five `OutputItemType`s, plus the two restore-only spellings of `on`, for F# and C# targets, on the entry's edge and one step in. That is **1208 cells**. Both runs used the same test file: `main` in a worktree with its own target directory, at `3811aca`, one commit behind this base, with an unrelated change between.

| | exact | of which wrong | not exact but folding more than the build | wrong in all |
|---|---|---|---|---|
| `main` | 1148 | 409 (130 fold something the build lacks; 279 fold less than the build while called exact) | 0 | **409** |
| 1189c | 520 | 0 | 0 | **0** |

- **`main`'s wrong cells, by cause:** escaped asset lists; `on` (exact `Full`, where NuGet lets nothing through); `" true "` (exact nothing, where Deep flows); `IncludeAssets=";"`; `OutputItemType="Reference"`; a blocked C# entry edge.
- **1189c:** 688 cells decline, and 331 of those followed what the build has anyway.
- **Cost:** `main` answers 739 cells exactly and right; 1189c answers 520 exactly, all right, so 219 cells `main` answers right now decline. Most are `OutputItemType="Reference"` cells with the default `ReferenceOutputAssembly`, where the build happens to match `main`'s `Full`, but every value but the inert ones declines by design.

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/reference-contribution-declines-1189c eb1822d`.
2. Six probe builds of `OutputItemType` `Content`, `None` and `EmbeddedResource`, with and without `ReferenceOutputAssembly="false"`. With the default, Lib and Deep; with `false`, neither.
3. The rewrite. `cargo test -p borzoi --lib -- workspace::tests project_deferral project_graph` **failed four tests** first:
   - two transitive-policy tests, removed with the axis;
   - the `on` expectations, updated to the declines;
   - an explainer case, where a C# `on` reference is now named for its spelling instead of "output alone".

   Then the explainer fixtures that used `Content` as a non-inert item type moved to a made-up `Custom`. All passed (228), with the new pinned tests.
4. The grid and the group on the commit before the rebase: 26 passed; the grid gave 1208 cells, 400 exact, none wrong (323 s).
5. `main`'s grid in a worktree with its own target directory: 1148 exact, **409 of 1208 disagree with MSBuild** (the table above).
6. Change 6 (the escaped `ReferenceOutputAssembly`), then the unit tests (228) and both properties again.
7. The gate on the final commit:
   - passed: `cargo fmt --check`; `cargo clippy --workspace --all-targets --all-features -- -D warnings`; the featureless `cargo clippy -p borzoi-msbuild --lib`; `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-msbuild`; `cargo test -p borzoi-oracle-harness hostile::`.
   - `cargo test -p borzoi`: 1177 unit (2 ignored), 773 integration (29 ignored), all passed, including the pinned gap and every `reference_set_msbuild_diff` fixture.
   - `edge_grid_matches_msbuild`: 1208 cells, 520 exact, 688 declined (331 following what the build has), **none wrong**.
   - `bash tools/ci/corpus-sweeps.sh lsp`: every step passed.
   - I stopped one earlier gate run partway, to make change 6; it had passed fmt, clippy, docs and hostile.
8. `origin/main` moved (`64770f9`, a `borzoi-sema` corpus test only). The rebase was clean. On `b673e2c` these passed: workspace clippy, `cargo test -p borzoi --lib` (1177) and `reference_set_msbuild_diff::` (25 passed, the grid ignored). The integration suite, the grid and the sweeps last ran one commit earlier, on `0dd33a3`.

## Mutations

Each mutation fails a unit test:

| Mutation | Caught by |
|---|---|
| NuGet's reading trusted where it disagrees with the build's | `exact_answers_are_the_literal_readings_and_follow_no_more`, `reference_output_assembly_splits_direct_output_from_transitive_flow` |
| Unmodelled metadata exact wherever nothing reaches | the property, `unmodelled_metadata_and_inert_item_types_answer_as_the_literal_reading` |
| `Reference` counted inert | `an_inexact_reference_is_reported_with_its_metadatum`, the reference-model property, `output_item_type_empty_asset_lists_and_blocked_csharp_edges` |
| `Content`, `None` and `EmbeddedResource` not inert | the reference-model property, `unmodelled_metadata_and_inert_item_types_answer_as_the_literal_reading` |

## Not checked

- Probe B and a package's `build/` props, as grid cells.
- The whole-project gate.
- The CI wiring of the grid, which is with the user.

## Next: 1189d

The `DisableTransitiveProjectReferences` axis, with the build-time-write fix, goes on `claude/disable-transitive-references-1189d` on top of this commit, in a later change.
