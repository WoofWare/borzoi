# Report: #1584, unread references are named in a default build

- **Commit:** `72dc2f6` on `claude/unread-references-are-named-1584`, one commit on `origin/main` `7ba24c3` (round 2; round 1 was `760c98b`, reviewed as `5965f1b`). It starts from `8f66c5838` (overnight), cherry-picked, and has a fresh message.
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

## Round 2: the first review's three findings

I started from `5965f1b` (the signed `760c98b`, tree identical) and kept its credit lines. The change was amended in place to `72dc2f6`, still one commit, on `7ba24c3`.

### 1. The hover sentence (P2)

**What the user now sees.** The `IncompleteAssemblies` sentence, shown under the `Unread` and `UnreadAndNotBuilt` shortfalls, is now:

> The analyzer hasn't read everything this project references: a referenced DLL or project couldn't be read, or it can't be sure which projects some project references, or what one of them contributes (this project's own references included). So any name that resolves into a referenced assembly, or that an `open` after its declaration could bring in again, could be shadowed by something it hasn't read — the analyzer declines all of them rather than guess. The server log names each DLL or project in doubt, and why.

**What the log line says.**
- The project-reference line reads "projects that could not be read, or whose own references are in doubt; the env's identity set is incomplete".
- Its `references=` field holds `(path, why)` pairs, and the DLL line holds `(path, cause)` pairs.

**Every `why` and cause that can appear**, with what the log names beside each. The sentence beside each is the one quoted above.

| Source | `why` / cause in the line | What the log names |
|---|---|---|
| `graph_doubt_edges`, suppressed node | "the project's own reference list could not be trusted" | the project whose list is in doubt (may be the entry) |
| `graph_doubt_edges`, inexact contribution | "the project's own reference list, or what a reference contributes, may lack assemblies the build references" | the project whose list is in doubt (may be the entry) |
| C#, sidecar off | "C# project references are off; reading one executes its MSBuild targets, analyzers and source generators, so a host that trusts the workspace enables them with the `enableCSharpProjectReferences` initialization option" | the C# reference |
| C#, no publish directory | "the entry project path has no parent directory" | each C# reference |
| C#, no launcher | "there is no .NET install whose own `dotnet` could start the C# sidecar" | each C# reference |
| C#, platform unknown | "which of its platforms the producer is built for is not known" | the C# reference |
| C#, no TFM | "no producer TFM known" | the C# reference |
| C#, sidecar empty | "the sidecar produced no metadata assembly" | the C# reference |
| F#, kind | "not an F# project" | the reference |
| F#, name | "no trustworthy output-assembly name" | the F# reference |
| F#, TFM | "no trustworthy TFM verdict" | the F# reference |
| F#, locator | "the project path has no parent directory" | the F# reference |
| F#, locator | "the bin directory could not be read" | the F# reference |
| F#, locator | "a bin subdirectory could not be read" | the F# reference |
| F#, locator | "a candidate output could not be examined" | the F# reference |
| F#, locator | "several TFM variants built and none selected" | the F# reference |
| DLL | "it could not be read: \<error\>" | the DLL |
| DLL | "it could not be parsed: \<error\>" | the DLL |
| DLL | "the assembly reader panicked parsing it" | the DLL |
| DLL | "its types could not be enumerated: \<error\>" | the DLL |
| DLL | "the assembly reader panicked enumerating its types" | the DLL |
| DLL | "its reader's results were lost" (a worker thread lost, unreachable in practice) | the DLL |

Each row is a DLL or a project, and each says why, so the sentence's "names each DLL or project in doubt, and why" holds for every row.

The table comes from reading every `ReferenceOutcome::Unread { why }` construction in `semantic.rs`: `graph_doubt_edges`, `csharp_project_ref_edges`, `plan_csharp_builds`, `fsharp_project_ref_outcome` and `locate_fsharp_output_dll`'s `Undecidable`. It also covers every `SkipCause::UnknownIdentity` construction.

The sentence holds `"can't be sure which projects some project references"` and `"this project's own references included"`, and `the_unbuilt_explanation_says_to_build_and_not_that_a_read_failed` checks both. I did not add an end-to-end test that the entry is named for its own doubted list: the line takes `refs.unread()` as it is, and the existing test the review cites produces such an edge.

### 2. The swap test's timing (P2)

The C# references are now `A.csproj` and `Bee.csproj`. Every rewrite of `App.fsproj` changes its length:
- the unrelated edit adds a comment;
- each swap changes the name's length by two.

So the size, and with it the stamp, moves whatever the file system's clock does. The library and corrupt-DLL rewrites change length too:
- the rebuild appends 512 bytes;
- mending writes the library's bytes in place of 19 bytes;
- breaking it again writes 20 bytes.

### 3. The DLL lines repeat (P3)

**The DLL causes now travel with the env.**
- `SkipCause::UnknownIdentity` carries its cause.
- The per-DLL sites (`read_dll`, `project_dll`, `enumerate_view_catching`) return the cause instead of logging it.
- `build_env_through` returns the unread DLLs with their causes, and `CachedAssemblyEnv::unread_dlls` holds them.

**`report_reference_shortfall` is now the one function** that takes what is wrong now (the unread references, the unbuilt ones and the unread DLLs) and writes only the difference from its record (`ReportedShortfall`, per env key).
- It runs once the env is kept or built, on both paths.
- A kept env passes its own DLL failures: it holds the same DLLs, confirmed by stamp.
- An uncached env (a retryable sidecar failure) still reports against the record, so a request that rebuilds while the sidecar is failing writes nothing new.

**Panics in stages that keep the DLL.** `catch_reader_panic` now traces its panic instead of printing it. A stage that keeps the DLL (AutoOpen list, forwarders, doc-ID dialect, existence index and the rest) is degraded and traced, like that stage's other failures, which were already `tracing::warn!`. A stage whose loss leaves the DLL unread puts the panic in its cause.

**The session** now has an F# library whose output is corrupt beside the unbuilt one. The library is built and rebuilt beside the unchanged corrupt DLL, then the corrupt one is mended and broken again:

| Step | Lines | Which |
|---|---|---|
| built | 3 | unread `A.csproj`; `MiniLibFs.fsproj` unbuilt; `Corrupt.dll` could not be parsed |
| steady | 0 | |
| unrelated edit | 0 | |
| A swapped for Bee (env kept) | 1 | unread `Bee.csproj` |
| swapped back | 1 | unread `A.csproj` |
| library built (env rebuilt) | 0 | |
| library rebuilt (env rebuilt) | 0 | |
| corrupt output mended (env rebuilt) | 0 | |
| broken again (env rebuilt) | 1 | `Corrupt.dll` |

It runs in both modes, request and fold.

**Mutations**, each restored:

| Mutation | Counts | Test |
|---|---|---|
| DLL list written whenever non-empty | 3, 0, 1, 2, 2, 1, 1, 0, 1 | fails |
| No report of a kept env, request path | 3, 0, 0, 0, 0, 0, 0, 0, 1 | fails |
| No report of a kept env, fold path | 3, 0, 0, 0, 0, 0, 0, 0, 1 | fails |

### Commands, round 2

- `cargo test -p borzoi --lib` over the session, single-case, `enumerate_*`, `catch_reader_*` and `one_failing_*` tests: 7 passed.
- `handlers::definition_availability`: 20 passed.
- The gate on `72dc2f6`, all passing: `cargo fmt --check`; workspace clippy with all features; `borzoi` clippy with default features; `borzoi` docs with `-D warnings`; `cargo test -p borzoi` (lib 1205 passed, `tests/all` 787 passed); `bash tools/ci/corpus-sweeps.sh lsp`.
