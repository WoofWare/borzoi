# Report: #1584, unread references are named in a default build

- **Commit:** `760c98b` on `claude/unread-references-are-named-1584`, one commit on `origin/main` `7ba24c3`. It starts from `8f66c5838` (overnight), cherry-picked, and has a fresh message.
- **Report branch:** `claude/cloud-report/1584`.

## Conflicts

There was one, in `semantic.rs` `read_dll`. Main now reads a DLL whole with its stamp (`read_stamped_whole` → `WholeRead`, through `project_read`), where the overnight base used `read_stamped_digest`. I kept main's reader and gave it the commit's `log_warn!`.

The commit's own test did not compile on main, because `build_env_from_dll_paths` now takes a `DatedObserver` and no coverage argument, and `build_assembly_env` takes package dirs and returns four values. I rewrote the test, as described below.

## The review's finding (P2), reproduced and fixed

**The finding.** The lines naming unread and unbuilt project references were written in `build_assembly_env`, which a kept env never reaches. With the sidecar off, swapping `A.csproj` for `B.csproj` leaves `EnvInputs` equal (no DLL, `incomplete: true`), so `keep_if_resolved_alike` keeps the env and nothing names `B.csproj`.

**Reproduced** as a mutation of the final code: reporting only where the env is built gives 0 lines at the swap step of the session test (below), with the test's precondition holding that the env was kept (`envs_built 0`, `envs_resolved_again 1`).

**The fix.**
- `report_reference_shortfall(project, refs, reported)` is a free function that writes the unread line and the unbuilt line, each only when its list differs from what was last reported and is non-empty, and returns the new record.
- `SemanticState::report_reference_shortfall(key, refs)` calls it with the record kept in `SemanticState::reported_shortfalls`, keyed like the env cache, `(ProjectId, root, ServedTfm)`. The record is held apart from the env, so a kept, dropped or rebuilt env does not reset it.
- It is called on both paths that resolve references for an env: `cached_assembly_env` (request path) and `env_still_served` (fold refresh). It runs before the env is kept or built and forces neither.
- `build_assembly_env` no longer logs.

**Said once.** The session test, `each_unread_reference_is_named_once_per_change`, runs in a child copy of the test binary, since libtest captures a test's own standard error. Each step writes a marker on standard error and runs one generation. It runs twice: `session` requests the env (`assembly_env_for_project`), and `fold-session` folds the project (`resolved_project_for`), whose cached fold confirms its env through `env_still_served`. The lines per step are the same in both:

| Step | Lines | Which |
|---|---|---|
| built | 2 | unread `A.csproj`; `MiniLibFs.fsproj` has no built output |
| steady | 0 | |
| unrelated edit (a comment) | 0 | |
| A swapped for B (env kept) | 1 | unread `B.csproj`, not `A.csproj` |
| swapped back | 1 | unread `A.csproj` |
| library built | 0 | |

## Mutations

Each was run against the session test and restored.

| Mutation | Session counts | Test |
|---|---|---|
| Report only where the env is built (the review's case) | 2, 0, 0, 0, 0, 0 | fails |
| No report on the request path | 0, 0, 0, 0, 0, 0 (`session`) | fails |
| No report in `env_still_served` | 2, 0, 0, 0, 0, 0 (`fold-session`) | fails |
| No record (`reported` always `None`) | 2, 0, 2, 2, 2, 1 | fails |
| `in_env` without the `Declined` arm | — | `a_project_whose_references_were_not_resolved_is_not_pointed_at_the_log` and `the_shortfall_changes_only_the_explanations_it_bears_on` fail |

The last row isn't a session mutation, so it has no counts.

## Every message that points at the log

1. **`IncompleteAssemblies`** (hover and go-to-definition, through `DefinitionUnavailable::explain`): "The server log names what couldn't be read, whether a referenced DLL or a project reference."
   - **Kept** under `Unread` and `UnreadAndNotBuilt`. The default build writes the DLL lines (four per-DLL causes, and the env's unknown-identity line) and the project-reference line.
   - **Not kept** under `Declined`: `in_env` passed `IncompleteAssemblies` through unchanged. A declined resolution names no unread reference, and its decline sites log only through `tracing`. This is the case the overnight commit left to #1612. #1612, which is still open, is about other `DeferredReason`s getting the unbuilt text, so I took this case here.
   - **Fix:** `in_env` now maps `(IncompleteAssemblies, Declined(_))` to a new `UnavailableReason::ReferencesUnresolved`, whose sentence doesn't point at the log. The `WithoutReferences` note under it says why the references weren't resolved.
   - **Test:** `a_project_whose_references_were_not_resolved_is_not_pointed_at_the_log` checks that, for every reason, every declined shortfall and every analysis, no explanation mentions the log, and that under `Analysis::Project` the body ends with the decline's note. It also checks that `Unread` and `UnreadAndNotBuilt` keep the pointer.
2. **`DEGRADED_NOTE`** points at "the server's message about that project". That is the `ShowMessage` toast from `report_deferral`, which every build sends, so it was left as is.
3. **Not a pointer, but for the reviewer:** `report_deferral`'s toast caps its causes at three, "(and N more)". Its comment says the log carries the omitted causes, but that line is `tracing::warn!`, which a default build doesn't print. The toast itself doesn't mention the log, so I left it alone.

No other user-facing string mentions the log. I searched `crates/lsp/src` for "log", "stderr" and "standard error" in strings.

## Names beside #1473

- #1473 (`claude/stale-saved-libraries-1473s`) grades a stale build as `ReferenceOutcome::NotBuilt` and writes its own `log_warn!` in `fsharp_project_ref_outcome`, on every resolution.
- This change's names are `ReportedShortfall`, `report_reference_shortfall` and `reported_shortfalls`, after `ReferenceShortfall`, which both changes use.
- Once both are in, #1473's line is the kind `report_reference_shortfall` exists to write once. A follow-up could fold its changed-source detail into the unbuilt list.

## Commands

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/unread-references-are-named-1584 origin/main` (`7ba24c3`), pushed empty; `git cherry-pick 8f66c5838`: one conflict, resolved as above.
2. `cargo check -p borzoi --tests`: the overnight test didn't compile (four errors, as described); rewritten.
3. `cargo test -p borzoi --lib -- semantic::tests::each_unread semantic::tests::a_default_build_names`: 2 passed (the session test, before and after adding its `fold-session` mode).
4. `cargo test -p borzoi --lib -- handlers::definition_availability`: 20 passed.
5. The five mutations above.
6. The gate on `760c98b`, all passing:
   - `cargo fmt --check`;
   - `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
   - `cargo clippy -p borzoi --all-targets -- -D warnings` (default features, so the non-`otel` tests are linted);
   - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`;
   - `cargo test -p borzoi`: lib 1205 passed (5 ignored), `tests/all` 787 passed (29 ignored);
   - `bash tools/ci/corpus-sweeps.sh lsp`.

   An earlier gate run was stopped, because I edited the tree while it ran (adding the `fold-session` mode). It vouched for nothing, and this run was started afresh on the amended commit.

## Not checked

- **The per-DLL lines are not deduplicated.** They are written whenever an env build projects a DLL that fails, which happens again only when an env is built again, not on a kept env or a served one. I didn't measure how often that is in a long session.
- **The `otel` build's output.** The tests are `cfg(not(feature = "otel"))`, and `log_warn!` forwards to `tracing::warn!` there.
- The whole-project gate (`tools/ci/project-corpus-gate.sh`), and macOS.
