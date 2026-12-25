# Port report: #1233 (the `.fsproj` buffer serves the build the workspace serves)

- Branch: `claude/buffer-serves-the-workspace-build-1233`
- Commit: `93c72d0` (one commit on `origin/main` `15a59e8`), squashing night commits `c283cedc2` then `0109476d6` (author dates 02:53:36 and 02:54:51; `c283cedc2` is the parent of `0109476d6`).
- Files: `crates/lsp/src/fsproj_diagnostics.rs`, `crates/lsp/src/workspace.rs`, `crates/lsp/tests/all/served_reference_grid.rs`.

## Defect still present on today's `main`

I applied only `0109476d6`'s test changes to an unmodified `origin/main` and ran `cargo test -p borzoi --test all served_reference_grid::`, which gave 3 passed and 2 failed:

- `a_missing_project_is_reported_only_where_the_verdict_holds_it`: the `InnerBuildDiscarded` row reported `referenced project does not exist: …/Missing/Missing.fsproj` where it should report nothing. That is the ticket's defect.
- `a_discarded_inner_build_reports_no_missing_project`: the rows for "an untrusted singular beside a plural" and "a caller-supplied TargetFramework the document may overwrite" both reported the missing project. The first row ("a TargetFrameworks the evaluator cannot read") did not get as far as the buffer: **its witness did not reach `InnerBuildDiscarded` on `main`** (`the witness's verdict is Certain([])`). See the next section.

On `main`, `workspace::buffer_evaluation` still hard-codes both served-build facts to `false`, and `serve_chosen_tfm` still records no served-build fact. Neither has changed since 22 December.

## Does the argument still hold on today's `main`?

Mostly yes, with one witness that no longer works.

- **The witness relied on an unmerged change.** The night branch's base had `3d94a84` ("lsp: a doubted TargetFrameworks serves no inner build (#1121)"), which is not on `main`. With it, `tfm_choice` returns `PluralUnknown` for any untrusted plural, even one whose list the walk holds. On `main` it returns `PluralUnknown` only when the walk holds no list. The night witness, `<Tfms>net8.0;net10.0</Tfms><TargetFrameworks>$(Tfms.Substring(0))</TargetFrameworks>`, gives the walk a list on `main`. So `main` reseeds `net8.0` and serves that inner build, whose verdict is `Certain([])`. That is correct and is not a discard.
  - **Fix (the only change to the commit's content beyond resolving the conflict):** the row's witness is now `<TargetFrameworks>$([System.String]::Copy('net8.0;net10.0'))</TargetFrameworks>`. The evaluator refuses that property function (the same refusal the grid's `Incomplete` witness uses), so the walk holds no list and `main`'s `tfm_choice` returns `PluralUnknown`, which is `Discarded`. To MSBuild it is still `net8.0;net10.0`. I rewrote the test's doc comment to match.
  - The test asserts the workspace verdict is `InnerBuildDiscarded` before checking the buffer, so the row cannot pass without reaching that state.
  - Merge note: if #1121 lands later, both witnesses are `PluralUnknown`, so nothing breaks.
- **`TfmChoice` is unchanged.** `main` has the same six variants (`CallerOwned`, `BodyPinned`, `Reseed`, `Untrusted { may_dispatch }`, `NoneDeclared`, `PluralUnknown`), with the same `pass1_is_the_build` and `reseed`, which is everything `served_build` and its exhaustive test assume.
- **The workspace's behaviour is unchanged.** I compared `main`'s `select_target_framework` arm by arm against the refactor:
  - global plus overridable gives `discarded(true, false, None)`;
  - `!pass1_is_the_build` gives `discarded(false, true, None)`;
  - otherwise `Inner(pass1)`;
  - a reseed that comes back `AsSeeded` gives `Inner(pass2)` with pass 2's reads;
  - a reseed that comes back `Overridable` gives `discarded(true, false, Some(reads))`;
  - a parse failure gives `discarded(false, false, None)`.

  The refactor produces the same evaluation, build and `pass2_reads` in every arm.
- **The buffer serves the same evaluation as before; only its facts change.** The one difference is that a caller-supplied global the document may overwrite, with no reseed, is now marked `Discarded`. That matches the workspace, and the commit intends it.
- **`buffer_evaluation` has one caller on `main`** (the missing-project diagnostic), as on the night branch. `lang_version_refusal_diagnostic` still reads pass 1; that is outside this claim, as the night commit already noted.

## Conflicts

- `crates/lsp/src/fsproj_diagnostics.rs`, the doc comment on test `a_caller_seeded_unreadable_opt_out_keeps_both_surfaces_together`.
  - `main` had changed the opt-out shape the comment cites from `$(LocalNames)` to `$([System.Text.RegularExpressions.Regex]::Replace('TargetFramework', 'q', ''))`, the shape the test now uses. The night commit removed the sentences about the "concern".
  - Resolution: I kept `main`'s description of the attribute and applied the night commit's removal of the concern sentences.
  - I checked that the comment's remaining claim ("both surfaces serve pass 1 as discarded") holds on `main`: `CallerOwned` plus a global plus an `Overridable` pass 1 gives `Discarded { true, false }` on both surfaces.
- Neither commit had any other conflict.

## Commands and results

All were run through `nix develop --command …`; tests also ran under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo test -p borzoi --test all served_reference_grid::` on `main` plus the tests only | 3 passed, 2 failed (reproduction, above) |
| `cargo fmt --check` | clean |
| `cargo test -p borzoi --test all served_reference_grid::` | 5 passed |
| `cargo test -p borzoi --lib` | 1148 passed, 2 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | clean |
| `cargo test -p borzoi` (extra check: the whole suite) | lib 1148 passed, 2 ignored; `all` 769 passed, 28 ignored; other targets 1 passed, 0 + 2 ignored; no failures |

No exact manifest moved, and none was regenerated. Only `borzoi` was touched, so the featureless clippy/doc pair for `cst`/`assembly`/`msbuild`/`sema` does not apply.

## Mutations

Each mutation was applied, run, then reverted with `git checkout`.

| Mutation | What caught it |
|---|---|
| M1: the product change undone (`buffer_evaluation` serves `ServedBuild::Inner`'s facts whatever `build` is) | `a_missing_project_is_reported_only_where_the_verdict_holds_it` and `a_discarded_inner_build_reports_no_missing_project` both FAIL |
| M2: the buffer reports a reseeded inner build as `Discarded` | `a_reseeded_inner_build_reports_its_own_missing_project` FAILS (the control) |
| M3: `served_build` serves an `Overridable` seeded pass as `Inner` | `served_build_decides_every_reachable_point` FAILS, and so do the grid's `a_missing_project_…` and `a_cycle_…` |

## Overlapping unmerged changes: how each merges with this one

- **`origin/claude/fsproj-buffer-reuses-imports-763`** (`c044f56`) threads `documents: &RefCell<ImportDocuments>` through `buffer_diagnostics`, `evaluate_buffer`, `parse_buffer` and `serve_chosen_tfm`.
  - Merging it with this change:
    - in `serve_chosen_tfm`, add `documents` to the `parse_buffer` call that now sits inside `choice.reseed().map(|seed| …)`;
    - the destructuring `Ok((parsed, build))` stays;
    - the two new tests in `served_reference_grid.rs`, `a_discarded_inner_build_reports_no_missing_project` and `a_reseeded_inner_build_reports_its_own_missing_project`, each need the extra `buffer_diagnostics` argument (`ws.import_documents()`), as it adds to the existing grid test.
  - Its `workspace.rs` hunks (a `Workspace` accessor and tests) do not touch `select_target_framework`, `served_build` or `buffer_evaluation`.
- **PR #2060 (`claude/dated-observer`)** changes `Observer` to `DatedObserver` throughout `fsproj_diagnostics.rs`, `parse_with_optional_sdk` to return `Option<(ParsedProject, DatedReads)>`, `ServedEvaluation::pass2_reads` to `Option<DatedReads>`, and adds `began: ReadsBegan` to `select_target_framework`. This overlaps most in `select_target_framework`, which this change restructures.
  - Merging it with this change:
    - pass `began` into the `parse_with_optional_sdk` call inside the `choice.reseed().map(…)` closure;
    - `SeededPass` is built from `Some(Some((pass2, _)))` / `Some(None)`;
    - after `flatten()`, the `Inner` arm uses `Some((pass2, reads))` as `pass2_reads: Some(reads), parsed: pass2`, and the `Discarded` arm passes `pass2.map(|(_, reads)| reads)` in place of `pass2.read_set`.
  - In `serve_chosen_tfm`, only the observer type changes.
  - In the tests, the two new `buffer_diagnostics` calls need #2060's extra argument (`ws.reads_begin().began()`).
  - If both #763 and #2060 land, each new call takes both extra arguments, in whatever order the merged signature has.
  - I kept this change's diff in these functions to what the night commit had. Keeping `select_target_framework` unrefactored would have shrunk the overlap with #2060, but it would drop the "one function decides" half of the claim, so I did not.

## Not checked

- The ignored `lsp` sweeps (`tools/ci/corpus-sweeps.sh lsp`) and the whole-project gate (`tools/ci/project-corpus-gate.sh`).
- Codex review, which the brief leaves to the coordinator.
- macOS.
- No .NET SDK was discoverable in this container (`$DOTNET_ROOT is unset`), so the grid tests evaluated without an SDK resolver. Their witnesses are bare `<Project>`s that need none, but any test gated on an installed SDK ran in whatever SDK-less mode it has.
- `../fsharp` is absent; this change did not need it.

## For the reviewer

- The changed witness in `a_discarded_inner_build_reports_no_missing_project` (above).
- The commit trailer is `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, not the brief's `Claude Opus 5.6`, because this session ran on Opus 5.5 and the trailer should name the model that wrote it. As the brief asks, there is no `Claude-Session` line. Amend it if you want the brief's text.
- `served_build` panics on a seeded pass that does not match the choice. Both callers build `SeededPass` from `choice.reseed()`, so that panic is unreachable from them.
