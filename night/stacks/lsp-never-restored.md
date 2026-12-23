# A project that was never restored: the tests that come first

Stack `lsp-never-restored`. Branch: `claude/night/lsp-never-restored`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Borzoi reads three copies that can be out of date without noticing. An F# library's last DLL is accepted on its name, framework and existence alone (`fsharp_project_ref_outcome`). A C# library's metadata is refreshed only by a watch event. A project that was never restored is evaluated without its packages' build files, and the result is published as certain.

The plan has three groups, on two branches:
- **L, F# libraries (#1473), then C, C# libraries (#665), on one branch in the order listed.** L compares the source checksums in a DLL's debug file with each file as it is now, unsaved edits included. If one differs, the DLL is left out and the consumer's env is incomplete, as for a library that was never built. C has the C# helper report the files it compiled, and borzoi asks it again when one changes.
- **N, never restored (#1029), on a branch of its own.** Compile order, `#if` symbols and language version are withheld until NuGet's restore file says a restore succeeded. N1 and N2 can be done now. N3 to N5 wait until the fixes for #1600 and the diagnostics half of #1250 are on main.

Nothing was built or run for this plan. A read-only script, run for its first draft over the debug files of 137 F# builds on this machine, doesn't replace L1, but it shaped the rule:
- 403 of the 406 Compile items it could match were recorded, all with SHA-256. The other 3 were in a build whose directory had since moved, so the rule needs evidence that the DLL was built in this directory.
- 9 builds record a file called `unknown` in the project directory, with no checksum. Counting it as a missing file would decline those libraries for ever.
- In 17 builds the only file that differed was the generated `AssemblyInfo.fs`, usually because it holds the git commit. L4 handles that.

Changed after the review:
- Files are compared as raw bytes, so a source that isn't UTF-8 no longer makes its library look out of date.
- What the check reads joins the env's recorded reads, so the existing soundness sweep covers it.
- The hover stage is merged into L7, because on its own L7 would have shown an untrue message.
- 'Not restored' needs exact evidence.
- N4 is now one condition, and it doesn't change how files are parsed.

**Watch out for:**

- Stop after these two stages. The rest needs other sessions' work to be on main first.
- In flight: `sema-unread-references` stage 6 (#1600) must be on main before N3 starts. Its stages 3 and 6 also edit `definition_availability.rs`, near L7 and N3.
- In flight: `lsp-parse-inputs` ticket 1 (#1250, the diagnostics half) must be on main before N5 starts: it rewrites `withheld_notice` and `diagnostic_result_id`. Ticket 4 lists every place that may start a parse, which N5 adds to.
- In flight: `lsp-hover-reasons` tickets 1, 2 and 4 edit the reasons and `in_env`, as L7 does. Ticket 4 adds a note for `NotBuilt` alone; whoever merges second extends it to `OutOfDate`.
- In flight: `lsp-project-refs` ticket 2 (#854) changes `FsharpRefTarget` and where a library's output is looked for. L7 works on the edges afterwards. When both are in, L7's 'project directory' must be the directory #854 searches.
- In flight: `lsp-served-frameworks` stage 3 and `lsp-served-build` tickets 1 and 5 edit `served_evaluation`, `ServedFacts` and the causes in `project_deferral.rs`. N3 adds one arm to `served_defines` and one cause, and no field. Stage 3 also rewrites `enumerate_project`, which N3 leaves alone.
- In flight: `lsp-sdk-pick` stages 5 and 6 rewrite the start of `csharp_project_ref_edges` and `plan_csharp_builds`. C3 edits only the end of the loop, so expect a small merge.
- In flight: `lsp-sdk-ask` stage 5 adds a file and helpers under `csharp_sidecar/`. C2 adds its own file and one `mod` line.
- In flight: `lsp-confirmed-values` ticket 3 bounds the binary reads L3 and C3 use, and #1770 renames the digest one. Its ticket 1 pins a table of what is confirmed; add L7's third set to that table once both are in.
- In flight: `msbuild-no-possible-rejection` (#1779) deletes the 'MSBuild may reject' answer. N1's cell for it goes when that lands.
- In flight: `assembly-projection-and-readers` ticket 3 (#1728) edits two other functions in `pdb/metadata.rs`, where L1 adds one.
- In flight: No conflict tonight, but later: #1784's stage S9 rewrites `EnvEntry`, and #1782's stage 9 rewrites `build_env`. Both should start from L7.
- In flight: #1781, for #1044 only.
- Risk: Two of the reviewer's fixes were replaced by smaller ones. For the session test, a build of MiniLibFs with debug information would work, but L3's writer already makes a DLL with an id, needs no .NET, and the shortfall alone shows whether Lib was served. For N4, `compiler_floor_for_project` needn't change: only the project fold reads it, and N3 refuses that fold. The reviewer's other points held and are in the plan.
- Risk: After any edit to a library, its consumers lose every answer from any assembly until it is rebuilt. That is the ruling's accepted cost. In the 137 builds, 68 had a real source newer than the DLL, so expect to see it often.
- Risk: Each time a library goes out of date or comes back, its consumer's env is built again. `docs/incremental-lsp-plan.md` measures a cold build at 2.4 and 3.0 billion instructions on two projects. Further edits while it is already out of date don't repeat that.
- Risk: L7 hashes every recorded source of every referenced library on the first request, then costs one `stat` per source per message. After any watch event, each of those files is read again once, because a stamp is then confirmed by the file's bytes. Neither cost has been measured. Check for a superseding notification between libraries.
- Risk: L7 adds state to `confirmed_env`, where a mistake serves a stale answer without failing. L6 and the read-set sweep are the guards; don't weaken either to get L7 through.
- Risk: Generated sources count as sources. A generator that writes different text on each run, or for each target framework, would keep a library out of date after every build. None of the builds examined showed this, but L2 doesn't cover it.
- Risk: A client that normalises line endings when it opens a file with mixed ones makes that file look edited. The result is a decline.
- Risk: `sha2` isn't in `Cargo.lock`, so L1 needs the network once. The lockfile change should be that one crate.
- Risk: The C# helper takes about 14 seconds to load a project (#278). If a file it reports is rewritten on each run, C3 would ask on every request, which is why C3 must count the asks.
- Risk: N3 acts only when both properties read exactly. An unrestored project where one doesn't keeps today's answer, which may be a certain one. N1 pins those rows.
- Risk: N5 parses each file of an unrestored project once per language version, in the workspace sweep too.
- Risk: N3 to N5 can't be built on tonight's common base, because the two fixes they need are on two different branches. Tonight's N branch should stop after N2.
- Risk: L1, L2, C1, C2, C3, N1 and N2 can't be started without the .NET SDK; `nix develop` provides it. The first tests of L3, L4, L6, L7, N3 and N4 are pure Rust.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Pin what borzoi says of a project that was never restored

Stage N1 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; tests only, pinning what we answer today.

**Claim.** A closed grid crosses a restore state with what a package's build file changes: a Compile item, a define, the language version, or nothing. Each row pins the compile order, defines and language version borzoi publishes, whether it calls them certain, the cause where it declines, and what MSBuild evaluates once restored.

Restore states: no `obj`; `obj` with no NuGet file; restored; a failed restore; `obj` moved by `BaseIntermediateOutputPath`; `ImportProjectExtensionProps=false`; a project with no SDK.

Four more cells must keep today's answer in every later stage:
- a restored project whose walk met content it couldn't see;
- a restored project MSBuild may reject;
- a project with no SDK and an import that can't be followed;
- the version an unrestored project with no `LangVersion` is parsed at, which is its SDK compiler's default.

Rows where an unrestored project is given a certain answer that a restore would change go in one KNOWN_WRONG list. No package is installed: the grid writes `obj/<project>.nuget.g.props` and `.targets` itself, importing a build file beside them.

**First test.** New group `unrestored_project_grid`, with the real SDK and the condition oracle's `project` op, which the LSP's tests already drive. Smallest wrong cell: a net10.0 project with no `obj`, whose package adds `FROM_PACKAGE` to `DefineConstants`. Today the defines are certain and lack it. Restored, MSBuild has it. That is inferred from `Microsoft.Common.props` in SDK 10.0.401, which imports `$(MSBuildProjectExtensionsPath)$(MSBuildProjectFile).*.props`.

**Done when.** In every restored row, borzoi agrees with MSBuild or already declines. The manifest is exact in both directions. The grid also pins how borzoi reads `RestoreSuccess` and `ImportProjectExtensionProps` in each state, since N3 depends on both. If `ImportProjectExtensionProps` doesn't read as exactly `true` in an ordinary unrestored SDK project, say so: N3 would then never act.

**Files.** `crates/lsp/tests/all/unrestored_project_grid.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/manifests/unrestored_project_grid.txt (new)`

**Suites.** borzoi

## 2. Tests that want a restored project say so

Stage N2 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size S; tests only, pinning what we answer today.

**Claim.** Every borzoi test that evaluates a project under a real SDK, without restoring it, and expects a project fold, certain defines or a refused language version now calls one helper. `common::mark_restored(project)` writes the smallest file NuGet would: `obj/<project>.nuget.g.props` setting `RestoreSuccess` to `True`. No assertion changes.

One test is left alone and named in the commit: `on_demand_restore_populates_the_env_without_a_project_assets_json`. Its subject is a project with no restore, and it asserts that the project folds. N3 changes that assertion.

**First test.** A unit test of the helper: after `mark_restored`, a real SDK project's evaluation reads `RestoreSuccess` as exactly `True`. No new product test.

**Done when.** The crate's tests pass on today's product code. With N3's arm and N4's condition applied in a scratch build, the only tests whose results change are N1's grid and the one named above. No manifest moves.

**Files.** `crates/lsp/tests/all/common/mod.rs`, `crates/lsp/tests/all/sdk_project_fold_e2e.rs`, `crates/lsp/tests/all/sdk_language_diff.rs (`pinned_project`)`, `crates/lsp/tests/all/lsp_msbuild_user_extensions_e2e.rs`, `any other test whose result changes with N3's arm and N4's condition applied in a scratch build`

**Suites.** borzoi
