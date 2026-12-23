# Which assemblies a project's references give, and where they are found

Stack `lsp-project-refs`. Branch: `claude/night/lsp-project-refs`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** #829 and #1740 both edit enumerate_target in project_assets/enumerate.rs. #1189 and #1531 both edit reference_set_msbuild_diff.rs. The rest are one subject: a reference path or framework name read as something other than what MSBuild or NuGet means by it. The last two grade the result against the real tools and need .NET.

**Watch out for:**

- msbuild-package-items and msbuild-no-possible-rejection both rewrite large parts of item_pass.rs. #1189 needs only the ProjectReference capture of OutputItemType there; keep the edit to that.
- msbuild ticket #1025 edits State::into_project and #1034 splits a case out of project_file.rs::full_path. #1032 only calls and re-exports full_path.
- lsp-sdk-host, stage 5: rewrites plan_csharp_builds and CsharpPlan, which sit near graph_ref_targets. #854 must not change the C# half.
- sema-env-gaps, stage 3: gives build_env_from_dll_paths a new argument, so #1530's new test will need its call updated when the two meet.
- lsp-served-build edits resolve_node_uncached and GraphWalkPurpose in workspace.rs. #1189 edits compile_edge_kind, which it calls.

## 1. A project reference's contribution is exact only where it is the build's

Issue: [1189](https://github.com/WoofWare/borzoi/issues/1189). Size M. Value: wrong answer contrived.

**Claim.** Take a <ProjectReference> whose ReferenceOutputAssembly, asset filters and OutputItemType are known and which carries no unmodelled P2P metadata. compile_edge_kind calls its contribution exact only where it equals what the build references. The direct output is decided by MSBuild's == 'true' on the untrimmed value, and the transitive flow by NuGet's test on the trimmed value (empty, or 'true' in any case). A combination no EdgeKind can express is inexact: transitive flow without the direct output on an entry edge, an OutputItemType that can feed ReferencePath, or a blocked C# entry edge.

**First test.** In crates/lsp/src/workspace.rs's tests, extend `compile_contribution_is_sound_and_exact_against_the_reference_model` with ReferenceOutputAssembly `on` and ` true `, an asset filter `;`, and OutputItemType absent, Analyzer or Reference. Split `build_reach` into direct output (untrimmed) and transitive flow (trimmed), and delete the `csharp_blocked` exemption. Two failing inputs on an F# entry edge: `on` is an exact EdgeKind::Full today, but the build references Lib and not Deep, so it should be an exact OutputOnly; ` true ` is an exact None today, but the build references Deep and not Lib, so it should be inexact with no edge. Those answers come from the issue's review and from NuGet's source (GetRestoreProjectReferencesTask reads the metadatum through MSBuildTaskItem.GetProperty, which trims it), not from a run.

**Files.** `crates/lsp/src/workspace.rs`, `crates/lsp/src/project_deferral.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/lsp/tests/all/reference_set_msbuild_diff.rs`, `crates/msbuild/src/lib.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/tests.rs`

**Suites.** borzoi, borzoi-msbuild

**Note.** Also expected on an entry edge: `false` with OutputItemType=Reference is inexact; IncludeAssets=";" is Full; a blocked C# edge is inexact with no edge. On a non-entry edge only NuGet's test counts, so `on` is an exact None and ` true ` is Full (from its source, not run). Keep `false` with OutputItemType=Analyzer exact, since it is the common way to reference an analyzer. A non-empty OutputItemType default in an item definition needs the same treatment (is_inert_project_reference_metadata skips it by name today). render_inexact_reference needs a true phrase for the new inexact cases. `reference_output_assembly_uses_msbuild_boolean_comparison` asserts Full for `on`, `yes` and `!false` and must change. In `fsharp_reference_output_assembly_vocabulary_matches_msbuild`, give OnLib a reference to a Deep project, and add a third library referenced with ` true ` that has a Deep of its own. That last one can't use matching_reference_identities, because we leave its Deep out on purpose: through both_reference_identities, assert that MSBuild lists the Deep and not the library, and that our graph is marked incomplete. If you can't run it against real MSBuild, say so. Item 11 of the issue (a write of whitespace alone read as empty) is not in this claim: list it in your last message.

**What the first reader found on 1189.** Items 1, 7, 8, 9 and 10 are done: unknown or unmodelled metadata is now inexact, a known blocker decides first, and render_inexact_reference names the metadatum. Items 2 to 6 are still live, because compile_edge_kind decides the direct output and the transitive flow with one MSBuild boolean and calls the result exact. Item 11 is also live, in resolve_string_metadata. `on` folds an assembly the build lacks, and the others leave out assemblies under an env that claims to be complete. Root cause: crates/lsp/src/workspace.rs::compile_edge_kind uses one `build_only` boolean for two separate decisions, the common targets' and NuGet restore's, and never sees OutputItemType because ResolvedItem does not capture it. asset_list_covers_compile also reads a list with no non-empty token as an empty allow-list, where NuGet uses the default. Expected results on an entry edge: `on` is OutputOnly; ` true ` is inexact with no edge, since NuGet flows Deep but Lib is absent; `false` with OutputItemType=Reference is inexact; IncludeAssets=";" is Full; a blocked C# edge has no edge and is inexact.

On a non-entry edge, `on` is an exact None, because NuGet omits the reference from the owner's graph.

Keep ReferenceOutputAssembly=false with OutputItemType=Analyzer exact: it is the common way to reference an analyzer project. Use a short list of OutputItemType values known not to feed ReferencePath and make everything else inexact.

OutputItemType is also skipped by name in item definitions (is_inert_project_reference_metadata), so a non-empty default there needs the same treatment.

`reference_output_assembly_uses_msbuild_boolean_comparison` asserts Full for `on`, `yes` and `!false`, and must change.

render_inexact_reference assumes that an inexact reference with no unknown field has unresolved metadata; it needs a true phrase for the new cases.

Item 11 (a whitespace-only taken write such as &#32; read as empty) is a separate small change in borzoi-msbuild's resolve_string_metadata. Land it as its own commit; answering Unknown there is sound.

The differential must be run against real MSBuild before this lands, since the model comes from source and from review notes.
- crates/lsp/src/workspace.rs:3598 'Some(borzoi_msbuild::msbuild_boolean(v) != Some(true))' decides both routes
- crates/lsp/src/workspace.rs:3602 'return CompileContribution::exact(None);' before OutputItemType is considered
- crates/lsp/src/workspace.rs:3652 'Not claimed: that a `ReferenceOutputAssembly` known to compare true decides the direct output and the transitive flow alike'
- crates/lsp/src/workspace.rs:3658 'Not claimed: that a blocked C# entry edge's dropped output is all the build lacks'
- crates/lsp/src/workspace.rs:3702 asset_list_covers_compile answers false for ';'
- crates/msbuild/src/evaluator/item_pass.rs:584 'const INERT: &[&str] = &["OutputItemType", "ReferenceSourceTarget"]'

## 2. A symlinked .fsproj's output is looked for beside the link

Issue: [854](https://github.com/WoofWare/borzoi/issues/854). Size S. Value: wrong answer contrived.

**Claim.** An F# project reference's output is looked for under the directory of the project path the graph walk evaluated, with only that directory resolved to its real path, never beside a symlinked project file's target. The canonical file path is still the key into the assets-derived maps. Covers F# references through a symlinked .fsproj in the standard bin layout.

**First test.** Unit test in crates/lsp/src/semantic.rs beside graph_ref_targets_canonicalises_existing_targets (cfg(unix)). ws/R/R.fsproj is a symlink to vault/Q/Q.fsproj, and both ws/R/bin/Debug/net8.0/R.dll and vault/Q/bin/Debug/net8.0/R.dll exist. Build a graph with an entry and the node ws/R/R.fsproj (Known(net8.0), output name R), then run graph_ref_targets and fsharp_project_ref_edges. Today the edge resolves to the DLL under vault/Q/bin; it should be the one under ws/R/bin. With only the ws/R copy, today's outcome is NotBuilt. MSBuild's answer is inferred from MSBuildProjectDirectory being the link's directory.

**Files.** `crates/lsp/src/semantic.rs`

**Suites.** borzoi

**Note.** Give FsharpRefTarget a second field, canonicalise(parent of node.path) joined with the file name, and pass that to locate_fsharp_output_dll. Resolving the directory keeps today's paths for symlinked directories such as macOS's /var. The issue asks for a check against MSBuild, which can be one more fixture in reference_set_msbuild_diff if .NET is available. A symlinked .csproj has the same defect and is outside the claim; list it in your last message.

**What the first reader found on 854.** graph_ref_targets still replaces each F# node's path with its canonical path, and locate_fsharp_output_dll takes bin from that path's parent. For a symlinked project file that is the link target's directory, so the env misses the real output or folds in another build's DLL. Root cause: crates/lsp/src/semantic.rs::FsharpRefTarget holds one canonical path that serves both as the join key for assets entries and as the place to find the output. graph_ref_targets fills it with canonicalise(&node.path), which follows a symlinked project file. Suggested shape: give FsharpRefTarget a second field, canonicalise(parent of node.path) joined with the file name, and pass that to locate_fsharp_output_dll, keeping `path` for assembly_names.get. Resolving the directory keeps DLL paths unchanged for symlinked directories such as macOS /var, and stops one output appearing under two spellings. The tests that build FsharpRefTarget literals need the new field. Out of claim: C# targets are canonicalised in the same function and handed to the sidecar, so a symlinked .csproj has the same defect; file it separately. Two links to one project file still share an assets key. Independent of 829, but both can sit on one branch.
- crates/lsp/src/semantic.rs:3682 graph_ref_targets: `path: canonicalise(&node.path, observer)`
- crates/lsp/src/semantic.rs:4382 `locate_fsharp_output_dll(&t.path, Some(tfm), output_name, observer)`
- crates/lsp/src/semantic.rs:4434 locate_fsharp_output_dll: `fsproj.parent()` then `project_dir.join("bin")`
- crates/lsp/src/semantic.rs:5221 `MSBuild evaluates a project as it is spelt, not as the file it names`

## 3. Paths in an assets file are read from the project's own directory

Issue: [829](https://github.com/WoofWare/borzoi/issues/829). Size S. Value: wrong answer contrived.

**Claim.** The base for a project path recorded in an assets file is the real path of the project's directory (the lexical grandparent of the assets path as given, then canonicalised), never the grandparent of the assets file's link target. This covers a symlinked obj directory, a symlinked project.assets.json, a symlinked ancestor and the plain layout. A symlinked project directory keeps today's base.

**First test.** Unit test in crates/lsp/src/project_assets/mod.rs (cfg(unix), beside root_only_records_project_ref_tfm). Under a canonical temp root, ws/P/obj is a symlink to vault/deep/objP, whose assets file records project Q at `../Q/Q.fsproj`, and ws/Q/Q.fsproj exists. Call resolve_assemblies_root_only on ws/P/obj/project.assets.json. Today project_ref_tfms has no entry for ws/Q/Q.fsproj; it should map to Q's framework. Second case: create vault/Q/Q.fsproj too, and today Q's framework and assembly name are recorded against that unrelated project. The reference is NuGet's habit of writing paths relative to the project file, from memory, not run.

**Files.** `crates/lsp/src/project_assets/mod.rs`, `crates/lsp/src/project_assets/enumerate.rs`

**Suites.** borzoi

**Note.** Compute the base from assets_path before canonicalising it, and pass that directory to enumerate_one and enumerate_one_for_tfm. Record the extra canonicalisation through the observer, and rerun env_read_set_soundness, whose Layout::Obj and Layout::AssetsFile cover these links. The SDK-less layout helper on branch lsp-829-assets-paths-through-symlinks is worth lifting; its assertion passes today and isn't.

**What the first reader found on 829.** resolve_assemblies_impl still canonicalises the assets file's own path and takes that path's grandparent as the project directory, so a symlinked obj or assets file moves the base of every recorded project path. Usually entries go missing, but a moved path can also land on another referenced project and give it the wrong framework or assembly name, so I don't treat this as only a decline. Root cause: crates/lsp/src/project_assets/mod.rs::resolve_assemblies_impl uses one canonical path for two jobs: the visited-set key, where it is right, and the base of relative project paths, where it is wrong. The change is to compute the base from assets_path before canonicalising it, and pass that directory to enumerate_one and enumerate_one_for_tfm. Leaving the symlinked project directory alone is deliberate: restore.rs records that a restore through such a link drops project references, so recorded paths can only come from a restore of the real directory, and those are relative to the real directory. Record the extra canonicalisation through the observer and rerun env_read_set_soundness, whose Layout::Obj and Layout::AssetsFile cover these links. Branch lsp-829-assets-paths-through-symlinks holds a test that passes today; its SDK-less layout helper is worth lifting, its assertion is not. How a wrong entry reaches the env, from reading only: project_ref_assembly_names is used when a producer's own output name is untrusted, and project_ref_tfms when a C# producer's framework recovery failed. If the maintainer regards symlinked obj directories as unseen in practice, this could be ranked last.
- crates/lsp/src/project_assets/mod.rs:138 `let canon = msbuild_observed::canonicalize(observer, &assets_path)` then `let assets_dir = canon.parent()`
- crates/lsp/src/project_assets/enumerate.rs:111 `let project_dir = assets_file_dir.parent().unwrap_or(assets_file_dir);`
- crates/lsp/src/project_assets/mod.rs:185 root-only mode skips a path that fails to canonicalise, silently
- crates/lsp/src/project_assets/mod.rs resolve_transitive_project_tfms: `top_csproj_path.parent()` joined with the recorded path, so the other reader already uses the project's directory
- crates/lsp/src/restore.rs:82 `A project whose directory is reached through a symlink is declined` ... `NuGet drops them`

## 4. Framework names in an assets file convert as NuGet converts them

Issue: [1740](https://github.com/WoofWare/borzoi/issues/1740). Size M. Value: wrong answer contrived.

**Claim.** A framework name containing a comma converts to exactly what NuGetFramework::parse followed by short_folder_name gives, or is declined when it does not parse, is unsupported, has no short name, or carries a profile. A name with no comma is returned unchanged, as today.

**First test.** Unit tests in crates/lsp/src/project_assets/enumerate.rs. (1) An assets file whose project.frameworks key is `net45` and whose only target key is `.NETFramework,Version=v4x5`: today enumerate_one finds that target; it must return TargetForTfmMissing, because NuGet can't parse the key (inferred from borzoi-nuget's parser, not run on NuGet). (2) A project-kind entry with framework `.NETFramework,Version=v4.10.2`: today the reference's tfm is `net4102`; NuGet gives `net4.10.2` (run on real NuGet, per issue 1717).

**Files.** `crates/lsp/src/project_assets/tfm.rs`, `crates/lsp/src/project_assets/enumerate.rs`, `crates/lsp/src/project_assets/closure.rs`, `crates/lsp/src/project_assets/error.rs`, `crates/nuget/tests/all/framework_diff.rs`

**Suites.** borzoi, borzoi-nuget

**Note.** It also settles #1709 and #1717; name them in the commit body. Return Option<String>. In lookup_target_for_tfm, None means the key doesn't match. In enumerate_target and transitive_project_tfms it is an error: widen ProjectRefUnresolved or add a variant that names the framework text. Don't just omit the reference, because project_ref_tfms' keys double as the list of recorded references. Decline profiles, since closure.rs cuts at the first hyphen and `net40-client` would match plain `net40`. Keep split_platform, platform_family and their tests. The rows for LONG_FORM_CORNERS need the NuGet oracle; if it isn't available, add them and say they are ungraded.

**What the first reader found on 1740.** long_to_short is still the hand-written conversion, and the target lookup and both producer-framework reads still use it, so a malformed or unusual long form gets a certain answer that is not NuGet's. borzoi-nuget is already a dependency of this crate, its parser is graded against the real NuGet, and restore/shadow.rs already converts target keys with it. Root cause: crates/lsp/src/project_assets/tfm.rs::long_to_short reimplements NuGet's rule by string slicing: it keeps every digit of a .NETFramework version whatever surrounds them, never drops trailing zeros, and passes .NETStandard and .NETCoreApp version text through unparsed. Its String return type also cannot say that a name did not convert. Closes 1709 and 1717.

Recommended answers to the issue's two open points. Return Option<String> from the helper. In lookup_target_for_tfm, None means the key does not match. In enumerate.rs and closure.rs, None is an error: ProjectRefUnresolved is the closest, but its message says the field is missing, so widen it or add a variant that names the framework text. Do not just omit the reference: project_ref_tfms' key set doubles as the list of recorded project references.

Decline profiles for now. closure.rs strips everything after the first hyphen, so `net40-client` would become base `net40` and could match a producer that declares plain `net40`, a new wrong answer. A profile fails to match today as well. The cost is that one profile-qualified producer now fails the whole read where its raw name was passed on before.

Keep the no-comma passthrough. Parsing short names would normalise aliases and user spellings that callers compare by text.

Delete long_to_short's own tests with it, but keep split_platform and platform_family and their tests; the split_platform property stays, so tfm.rs keeps its row in hostile/boundaries.tsv. closure.rs and enumerate.rs test helpers also call long_to_short (closure.rs:1104 and 1157, enumerate.rs:1409).

Add the issue's table of long forms to LONG_FORM_CORNERS in framework_diff.rs; that is the part that needs the NuGet oracle. Nothing is worth lifting from branch test-harden/lsp-tfm: its tests grade the function being deleted.
- crates/lsp/src/project_assets/tfm.rs:59: rest.chars().filter(|c| c.is_ascii_digit()).collect()
- crates/lsp/src/project_assets/enumerate.rs:334: .filter(|(k, _)| !k.contains('/') && tfm::long_to_short(k) == tfm)
- crates/lsp/src/project_assets/enumerate.rs:146: tfm: tfm::long_to_short(producer_tfm)
- crates/lsp/src/project_assets/closure.rs:218: let full_producer_tfm = tfm::long_to_short(producer_long_tfm);
- crates/nuget/src/framework.rs:266: fn digit_concat (falls back to dotted when a part is over 9)
- crates/nuget/src/framework.rs:183: fn parse_long_version (rejects 4x5)

## 5. A project path MSBuild refuses never shares another project's id

Issue: [1032](https://github.com/WoofWare/borzoi/issues/1032). Size S. Value: wrong answer contrived.

**Claim.** On Unix, for every rooted path, two spellings share a ProjectId only if borzoi_msbuild's full_path accepts both, or they are byte-equal. A spelling full_path refuses (a backslash, a NUL, not UTF-8, a trailing separator, or the root) keeps its own spelling and key, so evaluating it reaches ProjectFile::read, which refuses it.

**First test.** In crates/lsp/src/semantic.rs, beside a_backslash_spelling_is_not_collapsed_onto_another_project: assert_ne!(ProjectId::new("/w/App.fsproj/"), ProjectId::new("/w/App.fsproj")), and the same for "/w/\0/../App.fsproj". Today both pairs are equal. Then in crates/lsp/src/workspace.rs: write App.fsproj in a TempDir, call ws.project(App.fsproj), which is Some, then ws.project("App.fsproj/"). Today that is Some; it must be None, as ProjectFile::read gives an empty cache. Finish with a property over generated spellings. MSBuild's answer is taken from project_file.rs's documentation, not run.

**Files.** `crates/lsp/src/semantic.rs`, `crates/lsp/src/paths.rs`, `crates/msbuild/src/lib.rs`, `crates/lsp/src/workspace.rs`

**Suites.** borzoi, borzoi-msbuild

**Note.** full_path is in a private module and needs a re-export. The refused spelling's key must hold the raw bytes (a PathKey constructor that doesn't fold), or Linux still drops the trailing slash. No route from a client to such an id was found, so this closes a hole in the type. A <ProjectReference Include="../Lib/Lib.fsproj/"> looks to have the same fault in the graph walk; it isn't covered, so list it in your last message. If you generate the spellings, boundaries.tsv needs a row.

**What the first reader found on 1032.** ProjectId::new keeps only a backslash spelling as written; everything else goes through lexically_normalize, which drops a trailing `/` and collapses a NUL or non-UTF-8 segment followed by `..`. ProjectFile refuses all of those, but Workspace::project looks the key up first, so `/w/App.fsproj/` is served App.fsproj's evaluation. Root cause: crates/lsp/src/semantic.rs::ProjectId::new re-implements one of ProjectFile's refusals (the backslash) instead of asking crates/msbuild/src/project_file.rs::full_path, and then normalises the others away. A second cause on Linux: crates/lsp/src/paths.rs::path_dedup_key folds by components, so even an unnormalised trailing `/` would vanish from the key. full_path is pub inside the private module project_file and needs a re-export from crates/msbuild/src/lib.rs. The refused spelling's key must hold the raw bytes (a PathKey constructor that does not fold), or Linux still collapses the trailing slash. I found no route from a client to such a ProjectId: UriExt::to_file_path refuses a NUL, and ownership walks build paths from directory listings, so this closes a hole in the type rather than a user-visible bug. A separate path has the same shape and is not covered by the claim: build_graph's edge targets are lexically normalised (crates/lsp/src/workspace.rs project_graph_impl), so `<ProjectReference Include="../Lib/Lib.fsproj/">` appears to be read as Lib.fsproj. I did not check what MSBuild does with that; file it separately if the implementer confirms it.
- crates/lsp/src/semantic.rs:5270 let path = if cfg!(unix) && absolute.as_os_str().as_encoded_bytes().contains(&b'\\') {
- crates/lsp/src/semantic.rs:5273 lexically_normalize(&absolute)
- crates/msbuild/src/project_file.rs full_path: if full.file_name().is_none() || spelt.last() == Some(&b'/') { return Err(NamesNoFile
- crates/msbuild/src/project_file.rs full_path: if spelt.contains(&0) || path.to_str().is_none() { return Err(NamesNoFile
- crates/lsp/src/paths.rs:106 fn component_fold: path.components().collect::<PathBuf>() (also drops a trailing `/`)
- crates/lsp/src/workspace.rs:2737 self.evaluated_of(&ProjectId::new(project_path))

## 6. Two references of one simple name are graded against FCS

Issue: [1530](https://github.com/WoofWare/borzoi/issues/1530). Size M. Value: test gap.

**Claim.** For two referenced assemblies of one simple name, every type the env built by build_env_from_dll_paths serves is the one FCS binds when FCS is given the raw reference list, not the kept one. The cells are a closed set: {lower first, higher first} x {different versions, equal versions} x {same token, differing tokens}, each side declaring one type of its own and one type both declare, plus a lower-version reference assembly beside a higher implementation. Cells found wrong are pinned as known wrong. No product code changes.

**First test.** New group crates/lsp/tests/all/same_name_unification_diff.rs, on the pattern of alias_resolve_through_diff with OracleRefScope::Exclusive. Shared.dll 1.0.0.0 declares `Shared.OnlyLow` and Shared.dll 2.0.0.0 declares `Shared.OnlyHigh`, both unsigned, referenced low then high. Probe `let f (x: Shared.OnlyLow) = ignore x` and the same for OnlyHigh. We answer OnlyHigh and have no OnlyLow. FCS's answer is inferred from its source, not run: the first registered DLL wins, so it binds OnlyLow and reports FS0039 on OnlyHigh. With the order reversed both should agree. Planted fault: a mask that keeps the lowest version must fail the higher-first cell.

**Files.** `crates/lsp/tests/all/same_name_unification_diff.rs`, `crates/lsp/tests/all/main.rs`, `crates/lsp/src/semantic.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi

**Note.** Give FCS the raw list; passing `kept` makes the grid vacuous. Record the reference order with each result. If first-wins is confirmed, don't fix the mask here: our list order isn't the compiler's, so the fix is its own ticket. Say plainly in the commit which cells are wrong, because the product answers from this mask today. semantic.rs changes only in the doc comment of unified_reference_keep_mask. Build the DLLs with inheritdoc_oracle's compile and compile_signed. Skip this ticket if there is no .NET.

**What the first reader found on 1530.** Nothing compares unified_reference_keep_mask with the compiler. The one grid with same-named versions (alias_resolve_through_diff) hands FCS only the references the mask kept, so it cannot see a wrong drop. FCS's current source registers the first DLL of a simple name and skips later ones, whatever their version or token, which contradicts the mask's highest-version rule, so this test may well expose a wrong answer. Root cause: crates/lsp/src/semantic.rs::unified_reference_keep_mask rests on a one-off probe recorded in its doc comment. crates/lsp/tests/all/alias_resolve_through_diff.rs filters the oracle's references by `kept`, so the oracle is masked to match the subject. Give FCS the raw list; passing `kept` makes the grid vacuous. The doc comment's FS0039 probe may simply have had the higher version first, so record the reference order with each result. fcs-dump pins FSharp.Compiler.Service 43.13.101 and I read a December 2026 checkout, so let the run decide. If first-wins is confirmed, the product fix is separate and is not just reversing the mask. Our list order is not the compiler's (package DLLs come from a BTreeSet, then framework DLLs, then edge_dlls sorted by path), and FCS registers framework DLLs before the others. Outside the framework-versus-package case the sound answer is probably to decline names the pair disputes. Differing tokens also matter: FCS compares simple names only, while we keep both. Small fixtures avoid the runaway type-check recorded at semantic.rs:4879 for System.Runtime. inheritdoc_oracle's compile and compile_signed can build the DLLs, including a signed one; versions can be set with an AssemblyVersion attribute in the source. A boundaries.tsv row is needed only if the cells are generated.
- crates/lsp/src/semantic.rs:4663 `fn unified_reference_keep_mask` (key is name and public-key token, keeps the highest version)
- crates/lsp/src/semantic.rs:5495 `unified_reference_mask_drops_lower_version_of_same_name_and_pkt` (hand-made identities only)
- crates/lsp/tests/all/alias_resolve_through_diff.rs:1096 `FCS reads exactly what the env was built from` and :1101 `if kept.contains(p)`
- fsharp/src/Compiler/Driver/CompilerImports.fs:2675 `if tcImports.IsAlreadyRegistered ilShortAssemName then` (returns the CCU already registered)
- fsharp/src/Compiler/Driver/CompilerImports.fs:1851 `IsAlreadyRegistered nm` compares `a.Name = nm` only

## 7. The reference-set differential compares files and public-key tokens

Issue: [1531](https://github.com/WoofWare/borzoi/issues/1531). Size M. Value: test gap.

**Claim.** For every framework-pack, package and F# project-output reference in the module's fixtures, our list and MSBuild's ReferencePath name the same canonical file; C# project references stay compared by identity alone. The public-key token is graded on one public-signed C# producer (through the sidecar's DLL) and one public-signed F# producer.

**First test.** In reference_set_msbuild_diff, factor the comparison into a function over (identity, canonical path, kind of reference), then add a planted-fault test. Build App referencing the F# project Lib, copy Lib's output to another directory, and put that copy in our list in place of the real path. Today the comparison passes because the identities are equal; it must fail and name both paths. MSBuild's answer is ReferencePath's FullPath, bin/Debug/net10.0/Lib.dll. Then add the signed fixtures, expecting the same non-null token on both sides.

**Files.** `crates/lsp/tests/all/reference_set_msbuild_diff.rs`

**Suites.** borzoi

**Note.** Tell C# references apart by our DLL lying under obj/borzoi/csharp-sidecar. A public-only key blob written by the test is enough for PublicSign. The path comparison may show a real difference: we take the highest installed targeting pack, while MSBuild uses the version its SDK names. If so, pin it and list it in your last message. Skip this ticket if there is no .NET.

**What the first reader found on 1531.** The module still compares only sets of manifest identities, and its own docs list both gaps as open under this issue number. No fixture sets SignAssembly, PublicSign or a key file. Root cause: crates/lsp/tests/all/reference_set_msbuild_diff.rs::{build_and_msbuild_reference_identities, our_reference_identities} project each DLL to its ManifestIdentity and discard the path, so a different file of the same identity compares equal. write_fsproj_ext and write_csproj_ext are never given signing properties. Tell C# references apart by our DLL lying under obj/borzoi/csharp-sidecar. A public-only key blob written by the test is enough for PublicSign. Path comparison may expose a real difference: our locator takes the highest installed targeting pack that has the framework, while MSBuild uses the version its SDK names, so an install with several SDKs can pick another patch release. If that appears, file it separately and pin it. Whether the sidecar's metadata-only emit keeps the public key is argued in the module docs but untested. 1482 (comparing with the Fsc invocation) is related but does not replace this.
- crates/lsp/tests/all/reference_set_msbuild_diff.rs:371 `fn both_reference_identities(` returns two BTreeSet<ManifestIdentity>
- crates/lsp/tests/all/reference_set_msbuild_diff.rs module docs: `No fixture strong-names a project, so the public-key token is graded on the framework and package DLLs alone`
- same docs, `Which file, where identities coincide ... only paths or contents would tell them apart (#1531)`
- crates/lsp/src/project_assets/framework.rs:28 `This is *not* full MSBuild rollForward logic — it just picks the highest`
