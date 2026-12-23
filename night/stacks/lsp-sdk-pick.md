# SDK discovery commits exactly what the host picks

Stack `lsp-sdk-pick`. Branch: `claude/night/lsp-sdk-pick`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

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

## 1. Grade discovery's verdict under every pinned hostfxr, and pin what we answer today

Stage S1 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size L; tests only, pinning what we answer today.

**Claim.** For a closed grid of hostfxr version x layout, a manifest records three things per row: discovery's verdict, the directory hostfxr returns, and the SDK the install's launcher traces. Versions: every library in BORZOI_HOSTFXR_GRADING. Layouts, a closed enum: plain; R named through a link; sdk linked to a sibling inside R; sdk linked out of R; SDK entry linked; pin admitted; pin not admitted; empty sdk; sdk.paths [$host$,alt] with and without a host SDK; [alt,$host$]; [alt] with an SDK in alt; [alt] with alt empty and an SDK in R; []; R/dotnet linked to another install while R holds no SDK; the same while R holds only SDKs the pin refuses. Rows where a committed verdict (a directory, NotFound or VersionNotSatisfied) disagrees with hostfxr or the launcher are listed in one KNOWN_WRONG constant, asserted wrong in both directions, so a later stage must empty it.

**First test.** Harness: the new group sdk_host_versions. Smallest wrong row: hostfxr 8.0.34, global.json {"sdk":{"paths":[]}}, R holding 10.0.100. We answer NotFound. hostfxr 8 returns R/sdk/10.0.100, because its sdk_resolver.cpp has no `paths` handling (read from source at v8.0.30; the grid measures it). Second wrong row: hostfxr 10, R with an empty sdk/ and R/dotnet linked to an install holding 11.0.100. We answer NotFound; the launcher's trace resolves the other install's SDK.

**Done when.** The manifest is checked in, every row outside KNOWN_WRONG satisfies certain-implies-exact against both hostfxr and the launcher trace, and no product file changed.

**Files.** `crates/lsp/tests/all/sdk_host_versions.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/all/common/hostfxr.rs (host an install with a given library)`, `crates/lsp/tests/manifests/sdk_host_versions.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Settles.** [1437](https://github.com/WoofWare/borzoi/issues/1437)

**Suites.** borzoi, borzoi-oracle-harness

## 2. Accept the pick under either of its two spellings

Stage S2 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size S; changes behaviour.

**Claim.** `confirm` accepts a success naming one directory, spelt exactly `realpath(root/sdk)/<entry>` or, where the root is R, `R/sdk/<entry>`. Both name the same directory whatever hostfxr says, so no per-version rule is needed. Every other spelling declines, as now.

**First test.** Harness: S1's grid, row (8.0.34, R named through a link, sdk/10.0.100). Today: UnsupportedLayout, 'it resolves [R/sdk/10.0.100] ... not realpath'. Reference: hostfxr 8.0.34 returns R/sdk/10.0.100 with code 0 (read from source, and reported by codex in #1447 for a linked sdk). Likely real layout, inferred and not reproduced: a Homebrew DOTNET_ROOT, which is a link into its Cellar, with a .NET 8 or 9 install.

**Done when.** The linked-R rows for hostfxr 8 and 9 move from declined to committed, no other row moves, and the stand-in tests in sdk_host_crosscheck still decline every other forged spelling.

**Files.** `crates/lsp/src/sdk_discovery.rs (SdkDiscovery::confirm)`, `crates/lsp/tests/all/sdk_host_versions.rs`, `crates/lsp/tests/manifests/sdk_host_versions.txt`, `crates/lsp/tests/all/sdk_host_crosscheck.rs (Forged::PickedSpeltApart, a trailing slash, must still decline; add the unresolved spelling as one that commits)`

**Deletes.**

- the #1447 comment at the comparison in SdkDiscovery::confirm

**Settles.** [1447](https://github.com/WoofWare/borzoi/issues/1447)

**Suites.** borzoi

## 3. Name the host root whatever sdk.paths lists

Stage S3 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size S; changes behaviour.

**Claim.** `SdkDiscovery::host_root` is `resolve_dotnet_root`'s answer for every global.json, not only one listing `$host$`. It stays None only where DOTNET_ROOT is unset and no PATH `dotnet` sits beside an `sdk/`. The search roots themselves do not change.

**First test.** Harness: crates/lsp/src/sdk_discovery/tests.rs. DOTNET_ROOT=<tmp>/dotnet holding 8.0.401, and global.json {"sdk":{"paths":["./dotnet"]}}, which names R by path and not as $host$. Today: UnsupportedLayout, 'discovery named no install root whose hostfxr to ask'. Reference: the devshell's hostfxr returns <tmp>/dotnet/sdk/8.0.401.

**Done when.** That case commits. A pick in a relative root that is not R still declines, now as outside the host's install. A paths list with no host root at all is still not MissingDotnetRoot.

**Files.** `crates/lsp/src/sdk_discovery.rs (expand_sdk_paths, the host_root field docs, module docs)`, `crates/lsp/src/sdk_discovery/tests.rs (declines_at_the_cross_check and its callers)`, `crates/lsp/tests/all/sdk_host_versions.rs`, `crates/lsp/tests/manifests/sdk_host_versions.txt`

**Deletes.**

- the 'only a list that names $host$ probes for it' branch in expand_sdk_paths

**Suites.** borzoi

## 4. Report an SDK missing only where the host says so

Stage S4 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size M; changes behaviour.

**Claim.** For an unversioned SDK name that a project asks for, `SdkDiscovery::resolve` returns NotFound or VersionNotSatisfied because no root runs an SDK only where R/dotnet runs from R and R's hostfxr returns 0x8000809b with no directory. Otherwise it is UnsupportedLayout, whose reason names what the model found and why the host did not confirm it. NotFound for a confirmed SDK that merely lacks the name is unchanged. The framework-pack probe (`Workspace::probe_dotnet_root`) is not covered: it goes on reading the model's own unconfirmed 'no root runs an SDK' and names the same root as today.

**First test.** Harness: S1's grid, the KNOWN_WRONG row (hostfxr 8.0.34, paths [], R holding 10.0.100). Today: NotFound. Reference: hostfxr 8 returns R/sdk/10.0.100. Expected: UnsupportedLayout. A second case must keep its answer: hostfxr 10 with an empty R/sdk still gives NotFound, confirmed by 0x8000809b.

**Done when.** KNOWN_WRONG is empty and deleted. The fixtures that expect NotFound for a named SDK host their install with sdk_host::hosted::host or common::hostfxr::host, and no assertion is loosened. The fixtures whose dotnet root holds only packs/ (runtime_project_state_in in tests/all/common/mod.rs and its copies) pass unedited; if one fails, the probe was changed and that is the bug. A decline's message names the missing or unlisted host/fxr where that is the cause.

**Files.** `crates/lsp/src/sdk_discovery.rs (resolve_across_roots returns 'no root runs an SDK' as its own outcome; resolve_picking confirms it, checking the launcher and host/fxr before it needs a helper; a method for the probe that maps the unconfirmed outcome to a root)`, `crates/lsp/src/workspace.rs (probe_dotnet_root calls that method; unresolved_sdk_name_decides_only_the_implicit_symbols' fixture)`, `crates/lsp/src/sdk_discovery/tests.rs (resolve_returns_version_not_satisfied_when_pin_unmet, empty_paths_list_returns_not_found, version_not_satisfied_unions_available_across_roots)`, `crates/lsp/src/fsproj_diagnostics.rs (missing_sdk_emits_warning's fixture)`, `crates/lsp/tests/all/ifdef_diagnostics_integration.rs (sdk_paths_empty_list_drops_repo_local_define)`, `crates/lsp/tests/all/sdk_host_crosscheck.rs (hold the drawn layouts' 'not found' and 'not satisfied' verdicts to the launcher's trace)`, `crates/lsp/tests/all/sdk_host_versions.rs`, `crates/lsp/tests/manifests/sdk_host_versions.txt`

**Deletes.**

- every entry of S1's KNOWN_WRONG, and the constant

**Settles.** [1303](https://github.com/WoofWare/borzoi/issues/1303), [1238](https://github.com/WoofWare/borzoi/issues/1238)

**Suites.** borzoi

## 5. Start every dotnet the LSP itself starts from the host root

Stage S5 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size M; changes behaviour.

**Claim.** The two places the LSP starts `dotnet` (on-demand restore and the C# sidecar) start R/dotnet, where R is the host root of the same environment discovery uses and R/dotnet runs from R. Where it does not, restore declines and the C# references are unread. The launcher is a `HostLauncher`, whose only constructor takes the environment and an observer. The dotnet root whose packs/ is read stays a separate value and does not change. This says nothing about processes the sidecar starts in turn (S6).

**First test.** Harness: crates/lsp/tests/all/restore_cone_globals.rs, whose recording `dotnet` scripts need no .NET. Put one at R/dotnet and one at alt/dotnet, set the env's dotnet_root to R, and call restore_to_scratch with alt as the dotnet root, which is what the probe names for paths ["alt","$host$"] with no SDK in either root. Today alt's script records the arguments. Expected: R's does. No reference tool: R/dotnet is the user's `dotnet` under the trusted-environment ruling.

**Done when.** No `dotnet` path is built in crates/lsp/src except inside HostLauncher. Every committed pick starts the same file as before. The C# plan's read set still moves when R/dotnet is made or deleted. restore_to_scratch, restore_to_scratch_assemblies, assembly_env_for_project, dotnet_root_for_project and start_sidecar keep their signatures. The project corpus manifests are byte-identical.

**Files.** `crates/lsp/src/sdk_discovery.rs (HostLauncher, from resolve_dotnet_root and launcher_runs_from)`, `crates/lsp/src/restore.rs (offline_restore_command and run_offline_restore take the launcher from the env they already have; restore_graph loses its dotnet_root argument)`, `crates/lsp/src/semantic.rs (CsharpReferences::Enabled carries the env; csharp_project_ref_edges, plan_csharp_builds and CsharpPlan; the_csharp_plan_s_read_set_is_sound; the resolve_reference_dlls unit tests)`, `crates/lsp/AGENTS.md`, `crates/lsp/tests/all/restore_cone_globals.rs (its env must name the dotnet root)`, `crates/lsp/tests/all/restore_graph.rs (restore_graph's calls)`, `crates/lsp/tests/all/sdk_paths_restore_launcher_e2e.rs (its control names another launcher through the env)`, `crates/lsp/tests/all/sdk_host_crosscheck.rs (the_builds_launcher)`

**Deletes.**

- semantic.rs::dotnet_exe_for
- the pick-root launcher and the PATH fallback in restore.rs::offline_restore_command

**Suites.** borzoi, borzoi-corpus-diff

## 6. Commit a pick in any listed sdk.paths root that R's hostfxr resolves, for evaluation and restore

Stage S8 of the plan for issue [1300](https://github.com/WoofWare/borzoi/issues/1300). Size M; changes behaviour.

**Claim.** A pick in any root sdk.paths lists commits exactly where R/dotnet runs from R and R's hostfxr returns that directory. On-demand restore for it runs R/dotnet (S5), which runs that SDK. No C# sidecar is started for a pick outside R: its C# references are unread, with the existing shortfall. The other root's hostfxr is never loaded, because it can be native code the workspace ships and no opt-in covers running it.

**First test.** Harness: sdk_paths_restore_launcher_e2e. The case paths ["../alt","$host$"], the host holding the lowest installed SDK and alt the highest, alt/dotnet linked to the devshell. Today: declines. Reference: R/dotnet run in the project directory resolves alt's SDK (host trace), and the restore's log names the highest SDK's NuGet, which the test already asserts differs from the lowest's. dotnet/fsharp's own global.json has this shape.

**Done when.** All six cases commit and each restore runs the committed SDK's NuGet. alt holds the highest SDK where the host holds one, and the lowest where the host holds none, so R's own SDK in the first kind and alt/dotnet in the second would each show another NuGet. For one alt case the framework pack root we read is the one R/dotnet msbuild reports. A unit test shows that a C# reference of such a pick is unread and that no sidecar was started. Picks in alt still decline under hostfxr 8 and 9 in S1's manifest. The project corpus manifests do not move.

**Files.** `crates/lsp/src/sdk_discovery.rs (confirm; is_the_host_root now serves the sidecar's check; module docs)`, `crates/lsp/src/semantic.rs (plan_csharp_builds declines a dotnet root that is not R; an_env_records_what_choosing_its_dotnet_root_read)`, `crates/lsp/AGENTS.md`, `crates/lsp/src/sdk_discovery/tests.rs`, `crates/lsp/src/workspace.rs (dotnet_root_for_project_names_none_for_a_pick_outside_the_host_root)`, `crates/lsp/tests/all/sdk_host_crosscheck.rs (the two OUTSIDE rows of must_decline become must_commit)`, `crates/lsp/tests/all/sdk_paths_restore_launcher_e2e.rs`, `crates/lsp/tests/all/sdk_paths_root_choice_e2e.rs`, `crates/lsp/tests/all/ifdef_diagnostics_integration.rs (sdk_paths_repo_local_sdk_outside_the_host_root_declines)`, `crates/lsp/tests/manifests/sdk_host_versions.txt`

**Deletes.**

- the 'outside the .NET host's install' decline in confirm, and the OUTSIDE verdict

**Settles.** [1664](https://github.com/WoofWare/borzoi/issues/1664), [1301](https://github.com/WoofWare/borzoi/issues/1301), [1509](https://github.com/WoofWare/borzoi/issues/1509)

**Suites.** borzoi, borzoi-corpus-diff
