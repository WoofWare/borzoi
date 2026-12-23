# Package items through the generic item tables: the graders, and `Update`

Stack `msbuild-package-items`. Branch: `claude/night/msbuild-package-items`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today `crates/msbuild/src/evaluator/item_pass.rs` walks PackageReference, FrameworkReference, PackageVersion and GlobalPackageReference in a capture of their own. It publishes six fields on `ParsedProject`, applies inline central versions, and keeps one doubt flag for all four types, with a list of causes. No product code reads any of it. The only readers are tests and the restore-cone probe (`State::read_items` in `reads.rs`), which reads a second, untrimmed copy of the same rows.

Two facts shape the plan:
1. The generic tables throw a whole list away on any `Update` that may run (`walk_generic_item_child` calls `invalidate_item_list`). The SDK updates PackageReference in every evaluation (`Microsoft.NET.Sdk.DefaultItems.Shared.targets` has two ungated ones). Moving the types without modelling `Update` first would lose every exact PackageReference list in the read census.
2. The dedicated walk is loud and the generic walk is silent. Deleting it removes the warnings the LSP shows on package elements of an open `.fsproj`. The issue doesn't mention this.

The change: grade and pin what the tables answer, teach them `Update` (it changes metadata, never identities), move the four types over, then delete the fields, the central-version step, the contexts and the causes.

No census list goes from exact to inexact. I expect seven census lines to go from tainted to exact, in two steps:
- S3: `KnownWebAssemblySdkPack` on hooked, net10, WoofWare.Incremental and PawPrint.Domain. An ungated `Update` in a workload manifest taints it today.
- S5: FrameworkReference, PackageReference and PackageVersion on `cpm/app/App.fsproj`. They are tainted only because NuGet.targets copies `@(GlobalPackageReference)`, which the capture refuses to read.

I read code, manifests and the SDK's files only. Nothing was built. I ran one Python port of a test generator. Where a stage's reference answer is inferred, it says so.

**Watch out for:**

- Stop after these four stages. The later ones edit functions that another session is deleting code from tonight (issue 1779).
- In flight: Issue 1779 (delete the may-reject judgement) edits the same functions: `State::into_project`, the `State` fields, and callers in item_pass.rs. Land one before the other. S1, S2, S4 and S6 barely touch those lines and can be written alongside it; S5, S8 and S9 can't. `update_may_strand` calls `rejection::operands_are_certain`, so #1779 has to keep that helper, or move it to directory_build.rs. #1779 also removes the `MayBeRejected` lines from the `fsproj_corpus` snapshots that S4 and S7 edit.
- In flight: PR 1157 (the `Update` batch model for #993, stopped in review) rewrites `update_may_strand` and its callers for Compile and PackageReference. After S5 its PackageReference half has no subject. Nothing here is worth lifting from it.
- In flight: The #1253 branch (metadata that names a property's file) may touch the metadata readers in item_pass.rs that S3 and S10 edit. I did not read that branch.
- In flight: PRs 1787, 1795 and 1773 work in property functions, workload resolution and the sandbox. I expect no overlap.
- Risk: The review: I checked all ten points against the code, and each names a real gap. In four places I took a smaller fix than the one proposed. (1) No second generator in S1: S2's generator was already about `Update`s, so it now covers all five types, the `@(T)` form, conditioned and `%(…)` metadata, item definitions and copies. (2) S4 does not wait for S2: its gate excuses the one file S2 deletes. (3) The three cause tests in S4 are deleted without a replacement, because an existing test on the same project requires the whole set to be certain. (4) S6 lists only the tests that remain, not all of them, because converted tests are deleted in the same diff; and the four proptests become 22 table rows, so no boundaries row is needed.
- Risk: Four gaps the review did not name, fixed here. S4's search pattern also matched the corpus manifest's facet names and an unrelated harness function. The five `fsproj_corpus` snapshots print the package fields, and S7 changes one of them. `State::package_versions_untracked` would be dead after S8. S3 moves package lines too, where a package item copies or names a plain list that was updated.
- Risk: The figures for the existing generator (projects 38 and 209) come from two independent Python ports, the reviewer's and mine, which agree. Neither was checked against a real run of the Rust generator.
- Risk: S5 can't be finished without .NET. The three cpm census lines and the corpus manifest need a real run (SDK 10.0.401, SDK 11 and the F# checkout). An agent on a machine without them should commit the Rust, say in the commit message which lines it expects to move, and not hand-write the values. The same holds for S3's four census lines.
- Risk: If the corpus differential shows a package facet diverging after S5, the generic tables are claiming something they shouldn't. That is the most valuable check in the stack: 65 real projects on which the package facet has always declined. Stop there and don't regenerate.
- Risk: The import-gate flag in S5 is a guard I couldn't show to be needed. The old capture withdraws on a gate that reads an SDK-tainted value even when no diagnostic was raised; the tables rely on opacity, which such a gate latches only when a diagnostic was raised or the value is stale. I found no input that separates the two. It should cost no census line: every ProjectReference line there is exact, and the same condition would already have withdrawn it.
- Risk: S3 relies on an `Update` never changing which items a list holds. That is true of MSBuild's evaluator as this repo documents it, and S2 grades it, but I did not read MSBuild's source.
- Risk: `Remove` and `Exclude` on generic lists compare every identity as a normalised path, though MSBuild compares a spelling holding `:`, `"`, `<`, `>` or `|` as written (`glob::compares_unnormalised`). So `Remove="a:b"` may wrongly remove `./a:b`. This is inferred from comments, exists today, and is outside every stage here: file it, don't fix it in S3.
- Risk: Between S5 and S9 package items are held twice: the tables answer the probe, and the old capture fills fields nothing reads. The stack can stop there safely, but it is a half-finished migration.
- Risk: S9 is very large, mostly deleted tests. Splitting it leaves dead code that clippy rejects, so review it by S6's list and by what remains rather than by the diff.
- Risk: After S10, tests evaluate item metadata that the shipped build doesn't, so a test build's read set can hold an `Exists` probe the product never makes. A smaller version of this difference exists today.
- Risk: Not done: the shipped walk still looks for `Directory.Packages.props` in every ancestor directory, because `detect_implicit_imports` finds all three files at once. After S8 nothing in `parse_fsproj_with_imports` uses that answer. Removing the probe would save a stat per directory but moves read-set counts, so it deserves its own change.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Pin every list the existing generic-items generator produces

Stage S1 of the plan for issue [1781](https://github.com/WoofWare/borzoi/issues/1781). Size S; tests only, pinning what we answer today.

**Claim.** For the first 300 projects of `fsproj_generic_items_generative_diff`'s fixed-seed sweep (seed 0x6e5e_71c5) and each of its 7 item types, the probe's verdict is pinned in a keyed manifest: `not exact`, or `exact` with the row count and the names marked unknown. This guards S5's move of the package types over `Include`, `Exclude`, copies, conditions and item definitions. It is not evidence for S3: only two of the 300 projects have a plain type with an `Update` after an `Include`. S2 covers that.

**First test.** `fsproj_generic_items_generative_diff::every_lists_verdict_is_pinned`, pure Rust. It must evaluate with an empty environment, because `common::oracle_environment` asks `dotnet` for a path. Key `case 0007 PackageReference`, value like `exact, 2 rows, unknown: pack`. The existing `clean_generic_lists_match_msbuild` already holds the same projects to MSBuild, so a line that becomes exact is also graded.

**Done when.** The manifest is checked in, keyed and listed in `.gitattributes`. The test passes twice in a row and fails on movement in either direction. The generator is unchanged, so the graded sweep draws the same projects.

**Files.** `crates/msbuild/tests/all/fsproj_generic_items_generative_diff.rs`, `crates/msbuild/tests/manifests/generic_item_verdicts.txt`, `.gitattributes`

**Suites.** borzoi-msbuild, borzoi-oracle-harness

## 2. Grade runs of `Update`s for the four package types and a plain type (#1151)

Stage S2 of the plan for issue [1781](https://github.com/WoofWare/borzoi/issues/1781). Size L; tests only, pinning what we answer today.

**Claim.** Over generated runs of 1 to 6 `Update`s between `Include`s, every exact list the probe returns is MSBuild's, in identities and in every name not marked unknown, in build and in design-time evaluation, and each case's verdict is pinned. The closed input set: one type per project, out of PackageReference, FrameworkReference, PackageVersion, GlobalPackageReference and a plain `Helper`; always an `Include` before the first `Update`; specs of 1 to 3 fragments with repeats within and across elements, or `@(T)` of the type itself, or `@(Source)` of another; the plain and hazard identities of the harness it replaces (`./Alpha`, `Alpha%20`, `Alpha.`, `.\Alpha`, a non-ASCII id); a gate or none on each `Update` and each group, drawn as in `batch_cond_strategy`; values that are literal, `$(…)` or `%(Identity)`, as an attribute or as a child element with or without a condition; one item definition for the type, or none; a copy `<Copy Include="@(T)" />` after the last `Update`, or none; a project directory that is ASCII or not.

**First test.** New group `fsproj_item_update_generative_diff`, a fixed corner run first: `<PackageReference Update="Alpha;Alpha" VersionOverride="1.0" /><PackageReference Update="Beta;Alpha" VersionOverride="2.0" /><PackageReference Include="Alpha;Beta" Version="1" />`. We decline the list today. MSBuild strands `Beta` and gives it the override (probed on dotnet 10, recorded in the doc of `update_may_strand`). The oracle's `itemsMeta` op takes no `designTime` today, so add it as the `project` op has it.

**Done when.** Both evaluation modes grade every exact list. The pin is a pure-Rust test of its own, with a fixed seed and an empty environment, so S3 and S5 can be checked without .NET. For each of the five types, at least a quarter of the pinned cases hold an `Update` naming an identity that an earlier `Include` of the type holds, counted from the generated document and not from our answer. A list whose `Update` sits under an undecided group gate is pinned `not exact`, and S3 leaves it so. The old harness's corners are rows here with today's verdict. At least a fortieth of PackageReference's cases are exact with an `Update`'s value certain; the other four types are pinned at zero today. The new file has a `boundaries.tsv` row that is not `pending`.

**Files.** `crates/msbuild/tests/all/fsproj_item_update_generative_diff.rs`, `crates/msbuild/tests/all/main.rs`, `crates/msbuild/tests/all/common/mod.rs`, `tools/msbuild-condition-oracle/Program.fs`, `crates/msbuild/tests/manifests/item_update_verdicts.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/oracle-harness/src/hostile/coverage.rs`, `.gitattributes`

**Deletes.**

- crates/msbuild/tests/all/fsproj_packageref_identity_generative_diff.rs, whose alphabet, corners and claim move here and are read through the probe; drop its `pending` row and lower PENDING_BACKLOG level 2 by one

**Settles.** [1151](https://github.com/WoofWare/borzoi/issues/1151)

**Suites.** borzoi-msbuild, borzoi-oracle-harness

## 3. The package differentials read the lists through the probe

Stage S4 of the plan for issue [1781](https://github.com/WoofWare/borzoi/issues/1781). Size L; tests only, pinning what we answer today.

**Claim.** Every test outside the crate's own unit tests that reads one of the six package fields either reads `parse_fsproj_reads` instead or is named in `deletes`. Through the probe, an exact list is graded on identities and on every name not marked unknown, and an inexact one is a decline. What each harness generates is unchanged. The identity harness S2 deletes is outside this stage.

**First test.** `fsproj_packageref_generative_diff::known_certain_fixture_reaches_oracle_and_matches`, read through the probe: `Gamma` as a FrameworkReference and `Beta` 2.0 as a PackageReference, both exact today and both MSBuild's. Then the LSP's `plain_net10_reaches_certainty_through_the_server_environment`: PackageReference exact and holding FSharp.Core.

**Done when.** `rg '\.(package_references|package_references_uncertain|package_reference_uncertainties|package_versions|global_package_references|framework_references)\b|PackageReferenceUncertaint|PackageRefOp' crates/msbuild/tests/all crates/lsp/tests` finds only fsproj_packageref_identity_generative_diff.rs, or nothing once S2 is in. The pattern asks for field reads, because the corpus manifest's facet names and the harness's own `project_graph::framework_references()` match the bare words. In the corpus manifest the package and framework facets of the 65 projects change text only, from `decline(package_references_uncertain: …)` to `decline(list not exact)`. That is a mechanical rewrite, confirmed on a machine with SDK 11 and the F# checkout. Fixtures that compared rows whatever the certainty (the central-version ones) still do.

**Files.** `crates/msbuild/tests/all/fsproj_packageref_diff.rs`, `crates/msbuild/tests/all/fsproj_packageref_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs`, `crates/msbuild/tests/all/all_projects_property_diff.rs`, `crates/msbuild/tests/all/fsproj_project_reference_read_diff.rs`, `crates/msbuild/tests/all/item_expression_separator_grid.rs`, `crates/msbuild/tests/all/fsproj_corpus.rs`, `crates/msbuild/tests/fixtures/fsproj-corpus/AssemblyCheck.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/fslex.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/FSharp.Core.Proto.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/FSharp.Core.Release.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/FSharp.Compiler.Service.Release.snap`, `crates/msbuild/tests/manifests/fsproj_msbuild_corpus_diff.txt`, `crates/lsp/tests/all/lsp_msbuild_user_extensions_e2e.rs`

**Deletes.**

- the cause renderers in fsproj_msbuild_corpus_diff.rs (`package_decline_class`, `package_uncertainty_summary`, `render_package_reference_uncertainty_cause`, `structural_package_reference_uncertainty_message`)
- in fsproj_packageref_diff.rs, `has_directory_packages_props_cause` and its one assertion
- in fsproj_packageref_diff.rs, three tests that inspect causes by kind: `sdk_style_netcoreapp_fsharp_property_functions_leave_no_cause`, `sdk_style_netcoreapp_workflow_gate_no_longer_cascades`, `sdk_style_netcoreapp_fsharp_path_property_default_is_inert`. They use the same project as `sdk_style_netcoreapp_fsharp_implicit_dependencies_match_msbuild`, which requires the whole set to be certain, so they add only a diagnosis
- in `sdk_style_cpm_version_override_matches_msbuild`, the two effective-version assertions (Newtonsoft.Json `13.0.1`, Serilog `2.0.0`): they describe the step S8 deletes, and MSBuild's items show no such version. The `VersionOverride` comparison stays
- the package and framework blocks of the five `fsproj_corpus` snapshots, which pin our own output and are held to nothing

**Suites.** borzoi-msbuild, borzoi

## 4. An `Update` changes a generic list's metadata, never its identities

Stage S3 of the plan for issue [1781](https://github.com/WoofWare/borzoi/issues/1781). Size M; changes behaviour.

**Claim.** The inputs are the `Update`s of a generic item type that `walk_generic_item_child` reaches, in a group the walk takes. Such an `Update` applies its metadata to the matching rows already in the list when all of these hold: its own gate is decided true; its spec is read exactly, with no SDK-tainted property; it cannot strand (`update_may_strand` is false); and its match is decided. A match is decided when both identities have the package-id shape (compared as ASCII ignoring case, whatever the project directory or platform), or both have an `item_spec::comparison_key` and neither is version-dependent (`key_is_version_dependent`) nor compared unnormalised (`glob::compares_unnormalised`). For any other reached `Update` that may run, every name it may write becomes unknown on every row of that type, present and later, and the identities stay as exact as they were. Outside the claim, unchanged: an `Update` under an undecided `<ItemGroup>` gate or in an undecided `<Choose>` branch still declines the whole list, through `ItemListsGatedByGroupCondition::apply` and `UndecidedChooseItems::apply`.

**First test.** `evaluator::reads::tests`, pure Rust: `<ItemGroup><K Include="a" M="1" /><K Update="a" M="2" /></ItemGroup>`, probe `K`. Today: `items: None, exact: false, tainted: true`. MSBuild: one item `a` with M `2` (inferred; S2 grades the shape). Second test, on a product answer: `<H Include="a.fsproj" /><H Update="a.fsproj" X="1" /><ProjectReference Include="a.fsproj;b.fsproj" /><ProjectReference Remove="@(H)" />`. Today the reference list is uncertain; MSBuild holds `b.fsproj` alone.

**Done when.** Matched rows go through `EvaluatedItem::with_metadata_applied`, so the trimmed `metadata` the old capture copies is updated too. One function gives a table's rows with definition defaults and unknown names applied, and `item_list_view`, `read_items` and `resolve_dependency_identity_sources` all use it.

Verdict manifests: no line that was exact becomes inexact or gains an unknown name. A line that becomes exact may list any unknown names, since the oracle grades the rest. Lines of plain types move, and lines of package types whose spec names a plain type through `@(…)`. `Helper` reaches the same floor of a fortieth as PackageReference.

Census: exactly four lines move, all `reads item KnownWebAssemblySdkPack`: hooked and net10 in the fixtures manifest, WoofWare.Incremental and PawPrint.Domain in the projects manifest. Each goes from `MSBuild 5; ours none, tainted` to `MSBuild 5; ours 5, identities agree, metadata agrees on 2 names` (the 2 is inferred from the cpm line and the literal `_RuntimePackInWorkloadVersionCurrent`). No exact line moves. This needs `restore_cone_census::fixtures`, and `bash tools/ci/project-corpus-gate.sh restore-cone` for the projects manifest, whose test is `#[ignore]`d. Without .NET, name the four lines in the commit message and leave both census manifests alone.

The `KnownWebAssemblySdkPack` bullet of the boundary plan is reworded. A project under a non-ASCII directory keeps its exact values. `helper_item_update_invalidates_captured_package_list` is restated.

**Files.** `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/reads.rs`, `crates/msbuild/src/tests.rs`, `crates/msbuild/tests/all/fsproj_item_update_generative_diff.rs`, `crates/msbuild/tests/manifests/generic_item_verdicts.txt`, `crates/msbuild/tests/manifests/item_update_verdicts.txt`, `crates/msbuild/tests/manifests/restore_cone_reads_fixtures.txt`, `crates/msbuild/tests/manifests/restore_cone_reads_projects.txt`, `docs/nuget-dgspec-boundary-plan.md`

**Deletes.**

- the two `invalidate_item_list` calls for `Update` in `walk_generic_item_child`

**Suites.** borzoi-msbuild
