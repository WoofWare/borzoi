# Bound and measure what is asked of the .NET host

Stack `lsp-sdk-ask`. Branch: `claude/night/lsp-sdk-ask`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Nothing was built or run.

What the code does today: the cross-check is on main and no longer spawns `dotnet`. `SdkDiscovery::confirm` (crates/lsp/src/sdk_discovery.rs) commits a pick only where three things hold. The pick lies in the host root R (`$DOTNET_ROOT`, or the first PATH `dotnet` beside an `sdk/`). `R/dotnet` runs from R. R's highest hostfxr, asked through `hostfxr_resolve_sdk2`, returns exactly that directory. Many of the related issues describe code that no longer exists.

Sorted:
- Already fixed, or about deleted code, no stage: 1295, 1302, 1309, 1313, 1314, 1316, 1317, 1347, 1364, 102.
- Declines or non-claims the rulings accept, no stage: 1307, 1308, 1436, 1461, 1499, 1280.
- Owned by others, not worth it, or a question for the maintainer: 1288 (PR 1243), 100, 1300, 1305, 1318.
- Real work, planned: 1303, 1238, 1306, 1315, 1437, 1447, 1509, 1536, 1538, 1545, 1664 (which settles 1301), and the restore half of 1622.

What is still wrong:
- 'No SDK' is answered from our model alone, so a pre-10 host that ignores `sdk.paths` makes it a wrong diagnostic.
- With no committed SDK, on-demand restore can start another root's `dotnet`, or the PATH one.
- Workload locators read R's manifests where MSBuild reads the root two levels above the SDK's real directory.
- `MSBUILD_EXE_PATH` moves the toolset and we still seed ours.

What is declined and need not be: a linked R under hostfxr 8 or 9, and every pick in an `sdk.paths` root other than R. dotnet/fsharp's own global.json lists `.dotnet` first, and the local checkout has one.

What changed after the review:
- S7 is cut. Roslyn's MSBuildWorkspace evaluates a C# project in a separate build host process, so the SDK the sidecar registers does not decide it. S6 now measures that process.
- S8 covers evaluation and restore only, and starts no C# sidecar for a pick outside R.
- S4 leaves the framework-pack probe alone, so it no longer breaks the packs-only fixtures.
- S5 takes the launcher from the environment, so no public LSP signature changes except the test-only `restore_graph`.
- S10 also fixes the evaluator's idea of which manifests are installed.

The other stages stand, and the numbers are kept.

**Watch out for:**

- In flight: PR 1795 (workload locators on SDK 8) and the #1253 branch: both edit crates/msbuild/src/sdk_resolver/workloads.rs. S9 and S10 should be cut on top of 1795.
- In flight: The LSP stamps and caches stream (1770, 1771, 1768, 1730, 1667, 1277): it edits ImmutableRoots in workspace.rs, which S10 touches, and the env code in semantic.rs, which S5 and S8 touch.
- In flight: PR 1243 (#1201): it edits sdk_discovery.rs, workspace.rs and the toolset seeds. Whichever lands second rebases, and its toolset_msbuild_version must take S8's rule for a pick outside the host root.
- In flight: Foundations 1782 and 1784, if they run tonight: both change how semantic.rs builds and confirms an env. S5 and S8 change only private functions there (csharp_project_ref_edges, plan_csharp_builds), so conflicts should be small.
- Risk: Review point on S4, half taken. The reviewer is right that S4 as first written would break every fixture whose dotnet root holds only packs/. I did not take the proposed fix, a commit hosting about ten fixtures. The eight fixture files I checked all use a project with no Sdk, so only the framework-pack probe reaches discovery. S4 now leaves the probe on the model's unconfirmed answer, as today. The cost is that the packs root for a project with no Sdk stays a guess. S4 does not make that guess worse, and such a project has no Build target to run.
- Risk: Review point on S5, taken further. The host root depends only on the environment, and restore_to_scratch and restore_graph already receive that environment. So the launcher needs no Workspace method, and restore_hostile_config_matrix.rs, csharp_sidecar/support.rs and csharp_sidecar_bundled_e2e.rs need no edit for S5.
- Risk: Review point on S8's test, adjusted. Giving alt the highest SDK in every case would hide a wrong launcher, because alt/dotnet linked to the devshell also runs the highest SDK. So alt holds the highest only where the host holds an SDK, and the lowest where it holds none.
- Risk: The build host evidence is from the strings and symbols of the Roslyn 5.3.0 assemblies in a built sidecar: a BuildHost-netcore directory with its own MSBuildLocator, FindBestMSBuild, set_WorkingDirectory, and the message '.NET BuildHost started from {ProcessPath} reloading to start from {DotnetPath} to match necessary SDK location'. Nobody has run it. S6 is the measurement, so plan no C# side change before it.
- Risk: If S6 shows a wrong SDK for a pick inside R (for example a producer under its own global.json), that wrong answer exists today and this plan does not fix it. It is behind the enableCSharpProjectReferences opt-in. Record it on #1622.
- Risk: S8 must not be 'fixed' by asking the other root's hostfxr. A repo-local `.dotnet` is workspace-shipped, and loading its library runs that code just because the project was opened. The one native call with no opt-in is allowed because its root comes from the user's environment.
- Risk: S8 without S5 would bring back #1622's wrong answer. If the stack stops early, stop before S8. The decline of the sidecar for a pick outside R belongs in S8's own commit.
- Risk: Several reference answers are read from source, not measured: hostfxr 8 and 9 ignoring sdk.paths and leaving a linked root unresolved (from v8.0.30 and v9.0.18, while the graded builds are 8.0.34 and 9.0.23), hostfxr 10 running an alt SDK on alt's frameworks, and the workload resolver's root. S1 and S9 come first so that each is measured. If a row disagrees, trust the row and stop the stage that depends on it.
- Risk: S4 turns 'SDK not found' into a decline for an install with no launcher or no host/fxr. Check those before needing a helper, so that a fixture with no helper and no install declines and does not panic. Where a fixture expects NotFound, host its install; do not weaken the assertion.
- Risk: S10 moves the devshell's workload reads to another root, because its SDK entries are links. Without the evaluator change every devshell project's manifests would count as outside the install and every compiled name would decline. If ImmutableRoots does not follow, answers stay right but each confirmation stats the manifests again. Add no Nix special case.
- Risk: S4 and S5 both edit sdk_discovery.rs, and S5 and S8 both edit plan_csharp_builds. S5 has no prerequisite and can run beside S1 to S4, with a small merge in sdk_discovery.rs.
- Risk: Machines with no .NET can run S12 whole, and the first tests of S5, S10, S11 and S13. S1 to S4 need only a `dotnet` muxer and libhostfxr files: DOTNET_ROOT holding `dotnet` and exactly one host/fxr version, and BORZOI_HOSTFXR_GRADING laid out as nix/hostfxr-grading.nix describes. the_verified_list_is_the_graded_set fails unless every listed version is there. S6, S8 and S9 need real SDKs, and S6 and S8 need two versions.
- Risk: Reviews of this area keep finding one more input to hostfxr. Answer those with the ruling (a stated non-claim or a decline), not with a new guard in the same stage.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Decline SDK resolution when MSBUILD_EXE_PATH is set

Stage S13 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size S; changes behaviour.

**Claim.** A build environment with a non-empty MSBUILD_EXE_PATH resolves no SDK, by the same rule as MSBuildSDKsPath: the name matched ignoring case, an empty value counted as unset. The closed list is those two names.

**First test.** Harness: crates/lsp/src/sdk_discovery/tests.rs, beside the MSBuildSDKsPath map tests, pure Rust: the override function over {MSBUILD_EXE_PATH: /other/sdk/10.0.112/MSBuild.dll}. Today it returns None, so discovery commits 10.0.401 and the walk seeds its directory as MSBuildBinPath. Reference: `dotnet msbuild -getProperty:MSBuildBinPath` reports 10.0.112's directory (#1315, observed on the devshell).

**Done when.** The function names whichever variable is set, the decline's message names it, and the real-MSBuild witness shows the toolset depends on it.

**Files.** `crates/lsp/src/sdk_discovery.rs (build_env_sdks_path_override, unmodelled_sdks_path_override, resolve_picking's reason)`, `crates/lsp/src/sdk_discovery/tests.rs`, `crates/lsp/tests/all/sdk_resolution_override_classification.rs (a witness reading MSBuildBinPath with and without the variable)`, `crates/msbuild/src/sdk_resolver.rs (runs_its_own_files' non-claim no longer names it)`

**Settles.** [1315](https://github.com/WoofWare/borzoi/issues/1315)

**Suites.** borzoi, borzoi-msbuild

## 2. Bound one hostfxr ask at 10 seconds in all

Stage S12 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size M; changes behaviour.

**Claim.** One HostfxrAsker::ask has a single budget of 10 s (SERVER_ASK) shared by the resident server and the fresh helper it falls back to. The helper gets what is left, and where nothing is left there is no fallback and no answer. Nothing has to classify why the server failed. ASK_STALL_BOUND becomes 10 s, plus the kill and reap of #1462.

**First test.** Harness: crates/lsp/tests/all/sdk_host_resident.rs with the `behaving` stand-in library, built by rustc with no .NET, asked with exe_dir /sleep, whose call sleeps 90 s. Today: the server's 5 s timer ends its call, then a fresh helper waits out its own 30 s, so the ask fails after about 35 s. Expected: it fails by about 10 s. Assert under 20 s, to allow for load. No reference tool: the contract is #1538's.

**Done when.** That test passes; a_call_in_the_server_that_does_not_return_is_ended_by_its_timer still gets its answer from the helper in the remaining 5 s; the compile-time assertion says 10.

**Files.** `crates/lsp/src/sdk_host.rs (ask_on_unix takes a deadline)`, `crates/lsp/src/sdk_host/resident.rs (ResidentHostfxr::ask, module claim)`, `crates/lsp/src/sdk_host/asker.rs (ASK_STALL_BOUND and its assertion)`, `crates/lsp/tests/all/sdk_host_resident.rs`, `crates/lsp/tests/all/sdk_host_verified.rs (a_server_that_does_not_respond_is_abandoned_at_the_deadline: no fallback once the budget is spent)`

**Deletes.**

- the SERVER_ASK + HELPER_DEADLINE sum

**Settles.** [1538](https://github.com/WoofWare/borzoi/issues/1538)

**Suites.** borzoi

## 3. Answer in the server's own process only on targets the gate grades

Stage S11 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** `answered_in_server` is true only for a listed version on aarch64 macOS or x86_64 glibc Linux, the two systems nix/hostfxr-grading.nix names. On any other target every library is answered in a fork. Answers do not change anywhere, and on the two graded targets nothing changes.

**First test.** Harness: crates/lsp/src/sdk_host/verified/tests.rs, pure Rust. Split out a function of (target, library) and exhaust {macos, linux gnu, linux musl} x {aarch64, x86_64} for a listed library. Today aarch64 Linux is answered in-process; it must be a fork. A second test reads nix/hostfxr-grading.nix and holds its `systems` line to the same two targets.

**Done when.** Only the two graded targets answer in-process, and adding a system to the nix file without adding the target fails the second test.

**Files.** `crates/lsp/src/sdk_host/verified.rs`, `crates/lsp/src/sdk_host/verified/tests.rs`, `crates/lsp/tests/all/sdk_host_verified.rs (expectations that assume in-server)`

**Settles.** [1536](https://github.com/WoofWare/borzoi/issues/1536)

**Suites.** borzoi

## 4. Report hostfxr asks per message in edit_counts

Stage S14 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** The generation event carries how many hostfxr asks that generation made and how many were answered in the server's own process, read from the asker the measured workspace owns. edit_counts prints them as two columns. The server process's own instructions are stated as excluded.

**First test.** Harness: crates/lsp/tests/all/sdk_host_crosscheck.rs, a_generation_asks_each_question_once. Read the asks from the counts end_generation returns and hold them to the asker's own. Today WorkspaceCounts has no such field. No reference tool.

**Done when.** The counts of two workspaces with their own askers do not mix, and the measured client still makes its own asker, so it pays its own server start. This stage is last and optional; stop it at the first review finding about the counters that does not bear on the claim.

**Files.** `crates/lsp/src/workspace.rs (WorkspaceCounts, end_generation)`, `crates/lsp/src/vfs.rs (the generation event's fields)`, `crates/lsp/examples/edit_counts.rs`, `crates/lsp/tests/all/sdk_host_crosscheck.rs (a_generation_asks_each_question_once)`

**Settles.** [1545](https://github.com/WoofWare/borzoi/issues/1545)

**Suites.** borzoi

## 5. Measure which SDK and which dotnet the sidecar's build host uses

Stage S6 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size M; tests only, pinning what we answer today.

**Claim.** For four closed layouts, a test records the SDK that evaluated a C# producer, the `dotnet` each process under the sidecar ran from, and the SDK R/dotnet build of the entry project uses. Layouts: one global.json over entry and producer pinning the lower installed SDK; the producer under a different global.json from the entry; a PATH `dotnet` that is not R's; a pick in alt whose alt/dotnet links to a third install. Rows where the producer's SDK differs from the entry build's are asserted wrong.

**First test.** Harness: crates/lsp/tests/all/csharp_sidecar. The producer defines a type named by $(NETCoreSdkVersion), so the metadata DLL says which SDK evaluated it. The sidecar is started through a shell wrapper that sets PATH, the working directory and COREHOST_TRACE, so the host trace says which `dotnet` each process ran. First row: one global.json pinning the lower SDK, with the sidecar's working directory outside the project. What we answer is not known. The package's strings suggest a separate build host picks its SDK from the producer's directory and restarts from that SDK's own `dotnet`, so this row may already match `R/dotnet build`. The fourth row is the one most likely to disagree.

**Done when.** All four rows are asserted, each disagreeing one marked as a known wrong answer that names the input which steered it, with no product change. If no row disagrees, say so in the test's docs: the sidecar half of #1622 is then only the case S8 declines.

**Files.** `crates/lsp/tests/all/csharp_sidecar/sdk_choice.rs (new)`, `crates/lsp/tests/all/csharp_sidecar/mod.rs`, `crates/lsp/tests/all/csharp_sidecar/support.rs`

**Suites.** borzoi
