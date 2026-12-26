# 1474c: the references handler returns why it has no list

Branch `claude/references-say-why-1474c`, one commit on 1474b (`c6e2a06`, on `origin/main` `a6b183f`): **`ff110611795089052fcb5446ddf2645268541d8f`**.

It was rebased onto the narrowed 1474b. The earlier version, `4aa489b` on 1474b `e26f1d4`, is described where it matters below.

## What it holds

The overnight commit `a8277bd`, plus a fix to one of `main`'s tests: #1600 landed after `a8277bd` was written, and its test of a file analysed alone stopped compiling. The message is new. It changes no answer the server sends: `references_response` maps every reason back to what the server sent before.

## Conflicts

1. **`crates/lsp/src/handlers/hover.rs`.** `a8277bd` splits `single_file_unavailable` into the function and `single_file_unavailable_reason`, so that references can ask for hover's reason without a hover. `main` (#1600) had since changed the function's body: it resolves against `super::single_file_env()`, which is marked as having read nothing, and it explains through `unavailable_hover(…, None)`. That helper applies `DefinitionUnavailable::in_env(None)`, which turns `IncompleteAssemblies` into `OpenedOverUnread` for a file analysed alone.

   I kept `main`'s env and the split. **My first resolution dropped the `in_env(None)` step.** The full `borzoi` suite caught it:
   - `handlers_hover::an_orphans_own_name_after_an_open_is_explained_not_described` failed;
   - `project_file_answers::a_project_files_answers_are_its_folds_records` failed.

   Hover had regressed to the `IncompleteAssemblies` sentence. The resolution now calls `classify(…).map(|u| u.in_env(None))`, as `main` does, and both tests pass. I'm noting the slip because the same bug would have reached 1474d and the final commit. They have been rebased onto the fixed commit.
2. **`main`'s #1600 test `an_orphans_own_name_after_an_open_has_no_references`.** It asserted `None` from `handle`, which now returns `Result`. It now asserts `Err(Symbol(DefinitionUnavailable { reason: OpenedOverUnread, analysis: SingleFile }))`, which is the reason hover gives at that cursor. (My first version pinned `IncompleteAssemblies`, matching the bug above. It is fixed in the same amend.)

3. **The narrowed 1474b's `project_references`** (rebase onto `c6e2a06`). 1474b now never answers a served implementation file alone; it answers `[]` as the project. `a8277bd` had instead returned `ProjectAnswer::NotServed { analysis, project_reason }`, which `handle` re-answered through the single-file analysis and then used the project's reason only if that found nothing.
   - I kept 1474b's rule and gave it `a8277bd`'s reasons.
     - Before the folds are read, a signature item is `NotServed { analysis: Signature }`, which still goes to the single-file read as a signature, as 1474b does.
     - Where the fold or the file's slot in it can't be had, the answer is the project's `Err(NotAnalysed)`.
     - A cursor the folds serve nothing at is `Answer { target_kind: "none", Err(project_reason()) }`.
   - `NotServed`'s `project_reason` field, and `handle`'s override that used it, are gone.
   - In `ResolverVerdict::Undecided`, `reads_inference` is `true`, as in 1474b.
   - 1474b's lib test `a_cursor_the_project_declines_is_not_answered_alone` now asserts `Err(Symbol(u))` with `u.reason == UntrackedName` (hover's reason at a method's label), still with mode `project` and no `find_references.single_file` span.
4. **`references_served_target_exhaustive`.** `a8277bd` counted cursors where the single-file fallback still lists, and asserted that count is zero. With no fallback, that counter (and its `(Ok, Ok) if served_here.is_none()` arm) is gone. An unserved cursor is graded like any other decline: its reason must be the classifier's over the same fold, or `NoName`. So a list there fails the test outright.

The other files of `a8277bd` applied cleanly.

## Is its argument still true on today's `main`?

Yes. `main`'s references handler still returns `Option<Vec<Location>>` and answers `[]` for a name it can't identify. `references_response` maps every reason back to what 1474b sent: `NoText` to null, everything else to `[]`. The pinned `references_refusals.txt` is unchanged by this commit.

## Commands run (all through `nix develop`, tests under `setpriv`)

On `ff11061` (main checkout, clean tree):

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi` | **pass**: 1180 unit, 775 integration (28 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 104 + 45 (29 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

Earlier, on the version based on the old 1474b:
- `792fe38` failed two hover tests, the `in_env(None)` slip above.
- `4aa489b` passed fmt, clippy and all of `cargo test -p borzoi`.

Those runs are superseded by the table above.

## Mutation

The project path's reason is never hover's: in `project_reason`, `Symbol(unavailable.in_env(..))` becomes `NoName`.

`cargo test -p borzoi --no-fail-fast -- references` gives three failures:
- `handlers::references::tests::a_cursor_the_project_declines_is_not_answered_alone` (lib), which expects `UntrackedName` at the label;
- `references_served_target_exhaustive::references_serve_the_served_target_at_every_cursor`;
- `references_refusals::references_beside_hover_at_every_cursor_of_every_situation`.

Restored afterwards.

## What I did not check

- The single-file path's reason was not mutated separately. `references_refusals` covers it in its no-project and non-evaluating situations, and the fixed #1600 test pins one value.
- The whole-project gate was not run. The server's answers do not change here.
- The coordinator has put 1474b on top of #2163, and that version is under review. This commit is still on `c6e2a06`. It will be rebased onto the parent of `refs/reviews/claude/equality-arguments-are-uses-1474b/4` when that appears, and this report will be updated.

## Doubts, for the reviewer

- **The single-file fallback inside a project's implementation file is gone.** 1474b removed it; this commit gives the decline a reason. Signature items and files outside the folds still go to the single-file analysis. #1601 (not on `main`) covers the same ground more broadly.
- `UsesUnknown::Symbol` carries hover's `DefinitionUnavailable`, so references' reason text is coupled to hover's wording, and the conflict above shows the coupling is real: a hover-side change moves the references reason. `references_refusals` checks the two agree at every cursor, which is what catches drift.
- Telemetry records zero counts for every reason. 1474e changes that for a refused empty list.

Co-author line: Claude Opus 5.5.
