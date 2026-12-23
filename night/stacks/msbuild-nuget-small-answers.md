# NuGet settings and download ranges, project paths, and fsc's assembly name

Stack `msbuild-nuget-small-answers`. Branch: `claude/night/msbuild-nuget-small-answers`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Five independent changes to code that no foundation plan and no other msbuild stack rewrites: NuGet's settings walk and dgspec reader, the project-path check, and the derivation of fsc's output name. They are grouped to fill one night. 1067 and 1066 belong together, because both edit fsc.rs and the assembly-name perturbation harness; they come last because nothing outside crates/msbuild calls that derivation yet.

**Watch out for:**

- The LSP ticket 1032 makes ProjectId::new ask project_file::full_path whether a path is accepted. 1034 changes only which error full_path returns, so either order works.
- The LSP tickets 763 and 1233, and foundation 1779's stages on fsproj_diagnostics.rs, edit parse_buffer, serve_chosen_tfm and the rejection messages. 1034 edits one error arm in the same file.
- The tooling ticket 1441 may edit the walk's list of file names in crates/nuget/src/settings.rs. 1084 doesn't change that list.
- Foundation 1121's `documents` stage changes how fsc.rs reads the documents' definitions. The two fsc tickets add beside that code. If it lands first, rebase them.
- Foundation 1300 may rewrite the premise of a_split_install_s_manifests_are_its_own in fsproj_assembly_name_perturbation_diff.rs. The fsc tickets add separate cases.

## 1. The config-file spelling commits only where NuGet's case belief can't matter

Issue: [1084](https://github.com/WoofWare/borzoi/issues/1084). Size M. Value: wrong answer contrived.

**Claim.** On Linux, a folder of the walk commits to a spelling only where NuGet's case belief cannot change the answer. That is so in two cases. One: at least one of the all-lower-case and all-upper-case spellings of the full path `<home>/.nuget` provably does not exist; a single missing spelling makes NuGet believe 'sensitive', whatever its other two folders say. Two: NuGet.Config is the only spelling present in the folder. Every other folder holding a config file declines. On macOS the committed file is the right one, and its spelling in `config_files` and `FolderOrigin::Config` is documented as a non-claim.

**First test.** In crates/nuget/src/settings.rs, beside walk_spelling_tests: a fake SettingsFs with home `/ci/home`, where every case-spelling of `/ci/home/.nuget` answers as a directory, and a project folder `/cs/project` where `nuget.config` and `NuGet.Config` are distinct files naming different globalPackagesFolder values. Give the fake a user config and an empty machine-wide folder. Today, on Linux, global_packages_folder_with commits to the folder named by `nuget.config`. If the temporary and working directories are also on the case-insensitive volume, NuGet loads only `NuGet.Config` and uses the other folder (inferred from PathUtility.cs and Settings.cs, not run). The expected answer after the fix is a decline. Required control, the ordinary Linux host: home `/home/u`, where `/home/u/.nuget` exists and `/HOME/U/.NUGET` doesn't, and a project folder holding only `nuget.config`. It commits today and must still commit. Then extend the exhaustive table in `the_walk_commits_to_a_spelling_only_in_its_domain` with the belief, comparing against a small reference function for NuGet under both beliefs.

**Files.** `crates/nuget/src/settings.rs`

**Suites.** borzoi-nuget, borzoi

**Note.** NuGet's test for one folder is `Directory.Exists(path.ToLowerInvariant()) && Directory.Exists(path.ToUpperInvariant())`, and it ANDs the three folders. So probing the home alone is sufficient: one missing spelling there decides the answer. Don't read the rule as 'neither spelling exists', which no ordinary host satisfies. NuGet probes the nearest existing ancestor of `<home>/.nuget`, but the model already declines without a user config inside `.nuget`, so that folder exists wherever we commit.

Make the probe through SettingsFs so the LSP's read set records it, and only when a spelling other than a lone NuGet.Config is present, so ordinary folders pay nothing. Only a not-found answer proves absence. Treat a non-ASCII home as 'not proved sensitive', since .NET's casing differs from Rust's for some letters. walk_config_file reads cfg!; pass the platform in as an argument if the test should also run on a Mac. settings_diff cannot grade the new case without a mount of the other case behaviour. The NuGet.Client checkout may lag the SDK's NuGet.

**What the first reader found on 1084.** walk_spelling still picks the spelling by host OS. On Linux it commits to the first spelling present even where NuGet's probe would say 'case-insensitive' and load NuGet.Config alone, so distinct nuget.config and NuGet.Config files can give a wrong packages folder. The macOS half only misspells the same file, and the on-demand restore already declines on that mismatch. Root cause: crates/nuget/src/settings.rs::walk_spelling (called from walk_config_file) takes NuGet's belief to be a function of the OS. NuGet ANDs a probe of three folders: the NuGet home, the temporary folder and the working directory. Probing the home alone is sufficient and avoids passing the working directory in: one 'sensitive' probe decides NuGet's AND. NuGet probes the nearest existing ancestor of `<home>/.nuget`, but the model already declines without a user config inside `.nuget`, so that folder exists wherever we commit. Make the probe through SettingsFs so the LSP's read set records it, and only when a spelling other than a lone NuGet.Config is present, so ordinary folders pay nothing. .NET's invariant casing differs from Rust's for some letters: treat a non-ASCII home as 'not proved sensitive'. `nuget.config` alone in a folder must still commit on an ordinary Linux host, which is the common case. The first test runs only on Linux because walk_config_file reads cfg!; pass the platform in as an argument if it should also run on a Mac. settings_diff cannot grade the new case without a mount of the other case behaviour. The NuGet.Client checkout may lag the SDK's NuGet.
- crates/nuget/src/settings.rs:912: match walk_spelling(cfg!(target_os = "macos"), &present, identities)
- crates/nuget/src/settings.rs:926: fn walk_spelling(, whose Linux arm ends Some(WALK_FILE_NAMES[*present.first()?])
- crates/lsp/src/restore.rs:701: recorded.as_deref() == Some(inputs.packages.config_files.as_slice())
- NuGet.Client/src/NuGet.Core/NuGet.Common/PathUtil/PathUtility.cs:445: private static bool CheckIfFileSystemIsCaseInsensitive()
- NuGet.Client/src/NuGet.Core/NuGet.Configuration/Settings/Settings.cs:30: PathUtility.IsFileSystemCaseInsensitive ? new[] { DefaultSettingsFileName }

## 2. A project path that isn't UTF-8 gets a warning that says why

Issue: [1034](https://github.com/WoofWare/borzoi/issues/1034). Size S. Value: wrong answer contrived.

**Claim.** On every host, a rooted project path that is not UTF-8 and holds no NUL is refused as its own `ProjectFileError` variant (say `NotUtf8`), whose message says MSBuild decodes the path to its U+FFFD spelling and so would load that other file, or none. The LSP shows it as one WARNING at the document head, as it does for `Backslash`. The path is still never evaluated. A path holding a NUL, the root, and a trailing separator keep `NamesNoFile` and its ERROR.

**First test.** In the unit tests of crates/lsp/src/fsproj_diagnostics.rs, beside `a_project_path_holding_a_backslash_is_a_warning`: `#[cfg(unix)]`, call `diagnostics_for("<Project />", <tmp>/\xff.fsproj built with OsStr::from_bytes, &env, &default_extras())`. No file has to exist, since the buffer is what is read. Today: one ERROR, "fsproj parse failed: project path ... names no file: ... or it holds a NUL". Wanted: one WARNING that names the respelling. Also change `project_file.rs::a_path_that_is_not_utf8_names_no_file` to expect the new variant, with `/w/\xff\0.fsproj` still `NamesNoFile`. That MSBuild evaluates the U+FFFD file when it exists is the issue's report; it was not re-run.

**Files.** `crates/msbuild/src/project_file.rs`, `crates/lsp/src/fsproj_diagnostics.rs`

**Suites.** borzoi-msbuild, borzoi

**Note.** The issue asks for an error where no file has the U+FFFD spelling and a warning where one does. That split is dropped: `Backslash` already warns without looking, and a look would be one more file-system read to record and confirm. Check for the NUL before the encoding. Decide the order against `Backslash` for a path with both, and pin it. `a_project_path_naming_no_file_is_refused` in tests/all/fsproj_property_table_diff.rs must keep passing unchanged. The arm to extend is in `buffer_diagnostics_observed`.

**What the first reader found on 1034.** `full_path` puts a NUL and a path that is not UTF-8 in one `NamesNoFile` refusal, and the LSP shows that refusal as an ERROR. Its text gives three reasons (the root, a trailing separator, a NUL), none of which is true of such a path. The evaluation declines either way, so only the diagnostic is wrong; no foundation touches this file. Root cause: `crates/msbuild/src/project_file.rs::full_path` joins two different facts in one condition: a NUL, which .NET refuses, and bytes that are not UTF-8, which .NET decodes into another name. `crates/lsp/src/fsproj_diagnostics.rs::diagnostics_for` then has no variant to match for the second. The issue asks for an error where no file has the U+FFFD spelling and a warning where one does. I dropped that split: `Backslash` already warns without looking, a look would be one more file-system read to record and validate, and "another file, or none" is true in both cases. Check for the NUL before the encoding. Decide the order against `Backslash` for a path with both, and pin it. `a_project_path_naming_no_file_is_refused` in crates/msbuild/tests/all/fsproj_property_table_diff.rs must keep passing unchanged.
- crates/msbuild/src/project_file.rs:176 `if spelt.contains(&0) || path.to_str().is_none() {`
- crates/msbuild/src/project_file.rs:177 `return Err(ProjectFileError::NamesNoFile(path.to_path_buf()));`
- crates/msbuild/src/project_file.rs:87 `ProjectFileError::NamesNoFile(p) => write!(` whose text reads "its full path is the root, it ends in a separator, or it holds a NUL"
- crates/lsp/src/fsproj_diagnostics.rs:202 `e @ (ProjectFileError::Backslash(_) | ProjectFileError::NotFullPath { .. }),` is the only arm that warns
- crates/msbuild/src/project_file.rs:227 `fn a_path_that_is_not_utf8_names_no_file() {` pins today's answer

## 3. A download dependency with several versions reads as NuGet reads it

Issue: [630](https://github.com/WoofWare/borzoi/issues/630). Size S. Value: missing answer.

**Claim.** A `downloadDependencies` entry whose `version` is a non-empty string reads as NuGet reads it: one DownloadDependency per non-empty `;`-separated piece, in order, each piece parsed untrimmed by VersionRange::parse. An empty or missing `version`, a piece that does not parse (whitespace included), and a repeated id all still decline.

**First test.** A new pure unit test module in crates/nuget/src/dgspec.rs (it has none today). Take the document that `minimal()` in tests/all/dgspec_diff.rs builds and give its net8.0 framework `"downloadDependencies": [{"name": "X", "version": "[8.0.31, 8.0.31];[9.0.0, 9.0.0]"}]`. Today parse_dgspec returns Err with reason Range(Malformed). NuGet reads two downloads, X [8.0.31] and X [9.0.0] (from the oracle's normaliseDgSpec op on SDK 10.0.401, per the issue; the reader's source agrees). Also assert `;[1.0.0];` gives one download, `;` gives none, and `""` and `[1.0.0]; ` decline; those four are inferred from the NuGet source.

**Files.** `crates/nuget/src/dgspec.rs`, `crates/nuget/tests/all/dgspec_diff.rs`, `crates/nuget/tests/all/restore_items_diff.rs`, `crates/nuget/tests/all/dgspec_resolve_diff.rs`

**Suites.** borzoi-nuget

**Note.** Real projects produce this: a restored dotnet-sdk project's dgspec holds `[6.0.302, 6.0.302];[8.0.100, 8.0.100]`, and our own writer joins versions with `;` and then cannot read its output back. NuGet throws on an empty or null `version` before splitting, so test the whole string for emptiness first. Then add the same spellings to `hand_cases` in dgspec_diff.rs, and make `replacement` generate multi-version strings when the parent is downloadDependencies. restore_items_diff's decline census should lose the `malformed range syntax` entries; check whether an assertion pins them. check_downloads in dgspec/resolve.rs already iterates over entries, but dgspec_resolve_diff should gain a two-version case with one present and one missing. This restore path runs only in shadow, so no served answer changes.

**What the first reader found on 630.** parse_dgspec hands a download entry's whole `version` text to VersionRange::parse, so `[a, a];[b, b]` declines as malformed, while our own writer (write_downloads) joins versions with `;` and then cannot read its output back. Real projects produce it: a restored dotnet-sdk project on this machine has a dgspec with `[6.0.302, 6.0.302];[8.0.100, 8.0.100]`. Root cause: crates/nuget/src/dgspec.rs::target_framework: the downloadDependencies loop calls range_value on the whole `version` string and pushes a single DownloadDependency, where NuGet splits on `;` and skips empty pieces. NuGet throws on an empty or null `version` before splitting, so test the whole string for emptiness first: `;` is valid with zero downloads, `""` is not. Then add the same spellings to `hand_cases` in dgspec_diff.rs, and make `replacement` generate multi-version strings (with empty and whitespace pieces) when the parent is downloadDependencies. restore_items_diff's decline census should lose the `malformed range syntax` entries; I did not check whether an assertion pins them. check_downloads in dgspec/resolve.rs already iterates over entries and needs no product change, but dgspec_resolve_diff should gain a two-version case with one present and one missing. B1 runs only in shadow, so no served answer changes.
- crates/nuget/src/dgspec.rs:837: Some((range_path, range)) => range_value(&range_path, range)?,
- crates/nuget/src/dgspec/restore_items.rs:2072: fn write_downloads, whose versions are joined with .join(";")
- crates/nuget/src/dgspec/restore_items.rs:181: parse_dgspec(&text).map_err(|decline| RestoreItemsDecline::Unreadable { decline })?;
- NuGet.Client/src/NuGet.Core/NuGet.ProjectModel/JsonPackageSpecReader.Utf8JsonStreamReader.cs:635: var versions = new LazyStringSplit(versionValue, VersionSeparator);
- dotnet-sdk/artifacts/obj/TemplatePackageDownloader/TemplatePackageDownloader.csproj.nuget.dgspec.json:221: "version": "[6.0.302, 6.0.302];[8.0.100, 8.0.100]"

## 4. Pack-time properties leave the assembly name derivable

Issue: [1067](https://github.com/WoofWare/borzoi/issues/1067). Size M. Value: missing answer.

**Claim.** Setting any of Company, Copyright, Product, PackageId, PackageIcon, PackageLicenseExpression, PackageReadmeFile, PackageTags, RepositoryType and RepositoryUrl outside the install, with a value in its grammar (FileName for PackageId, Text for the others), leaves the derivation in its domain, and the name it commits to is still the one fsc's -o: names. Every other unlisted property, and every item type and metadata name in the issue, still declines.

**First test.** In crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs, a must-commit case (Place::Body, name Copyright, value "Some text", must_commit "Demo") on the plain net10.0 project; cases() generates it, and the hostile values at every place, once the name is in ALLOWED_PROPERTIES. Today the derivation answers Unknown(Property("copyright")). A real build should hand fsc an -o: naming Demo.dll. That is inferred from the register, where no Fsc parameter is fed from these names, and from Authors and Description being admitted the same way; it was not run.

**Files.** `crates/msbuild/src/fsc.rs`, `crates/oracle-harness/src/msbuild_oracle.rs`, `crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs`

**Suites.** borzoi-msbuild, borzoi-oracle-harness

**Note.** This is the issue's stated first step, so the issue stays open for the rest. Three things move together: ALLOWED_PROPERTIES, INPUT_NAMES in the oracle, and the frozen baseline in fsc.rs's tests. OLD_PROPERTIES is asserted equal to production, and the environment movement properties are computed from it, so add a stated-widening list for properties like the existing WIDENED rather than editing OLD_PROPERTIES. An allowed property is also admitted as a global and as an environment variable, so the grader covers those places too. Run each new name with BORZOI_FSC_NAME_ONLY=<name>, which grades every case of it, because the default run samples only 40 non-must cases. If a name moves -o: or fails the build under a plain value, drop it from the claim. Without .NET, skip this and 1066.

**What the first reader found on 1067.** The three lists are as they were when the issue was filed: none of the names it cites is on them, and the census it quotes shows 6 of 6 pinned projects setting such names. The issue asks for one name at a time, so the implementable unit is its stated first step, the pack-time properties; the issue stays open for the rest. Root cause: crates/msbuild/src/fsc.rs::ALLOWED_PROPERTIES omits these names, so fsc::decide returns NameDecline::Property for a project that sets one, although they feed only packing and the generated assembly-info source. No corpus project commits after this alone, and nothing outside crates/msbuild calls the derivation. Three things move together: ALLOWED_PROPERTIES, INPUT_NAMES in the oracle, and the frozen baseline in fsc.rs's tests. OLD_PROPERTIES is asserted equal to production, and the environment movement properties are computed from it, so add a stated-widening list for properties like the existing WIDENED rather than editing OLD_PROPERTIES. An allowed property is also admitted as a global and as an environment variable, so the grader covers those places too. Run each new name with BORZOI_FSC_NAME_ONLY=<name>, which grades every case of it, because the default run samples only 40 non-must cases; deep_every_perturbation is not in tools/ci/corpus-sweeps.sh. If a name moves -o: or fails the build under a plain value, drop it. EmbeddedResource, Reference and InternalsVisibleTo do reach fsc and need gates of their own, so keep them out of this change.
- crates/msbuild/src/fsc.rs:256 ALLOWED_PROPERTIES holds Authors, Description, Version but no Copyright, Company, Product, Package* or Repository*
- crates/msbuild/src/fsc.rs:2169 return Err(NameDecline::Property(name.clone()))
- crates/msbuild/src/fsc.rs:2378 the_allowed_properties_are_the_baseline_s: assert_eq!(production, OLD_PROPERTIES)
- crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs:2608 every_admitted_input_can_be_set: each allowed property must be in INPUT_NAMES

## 5. Each inner build of a multi-targeted project gets its own name

Issue: [1066](https://github.com/WoofWare/borzoi/issues/1066). Size M. Value: missing answer.

**Claim.** For an outer evaluation whose TargetFrameworks is a trusted list in Grammar::Frameworks, the derivation gives the list of inner builds, and for each one, evaluated with that TargetFramework as a global, any name it commits to is the name of the assembly in that inner build's own Fsc invocation. An untrusted list, or one outside the grammar, declines, and the outer evaluation itself still names nothing.

**First test.** In crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs, a new test on a restored Demo.fsproj with <TargetFrameworks>net10.0;net8.0</TargetFrameworks> and one source. Deriving from the project today gives only Unknown(OuterBuild), and there is no call that returns the inner builds. fsc_args on the same project should report two invocations, with globals TargetFramework=net10.0 and TargetFramework=net8.0, each naming Demo.dll; the test asks for the inner builds, derives each, and compares it with the invocation of the same TargetFramework. Add a second case with an allowed AssemblyName. The oracle's answer is inferred from fsc_args' documentation, not from a run.

**Files.** `crates/msbuild/src/fsc.rs`, `crates/msbuild/tests/all/common/assembly_name.rs`, `crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs`, `crates/msbuild/tests/all/fsc_name_census.rs`

**Suites.** borzoi-msbuild

**Note.** The derivation for one inner build may pass as soon as the test is written; then this is a small helper plus its grading, not a rule change. Restoring net8.0 needs its targeting pack; crates/lsp/tests/all/reference_set_msbuild_diff.rs already builds a net10.0;net8.0 project, so follow its set-up. A conditional AssemblyName per framework still declines (#993), so don't expect names that differ by framework. The LSP already evaluates the chosen inner build under a TargetFramework global (crates/lsp/src/tfm_policy.rs), so a consumer needs no more than this.

**What the first reader found on 1066.** The outer evaluation still declines with OuterBuild, and nothing derives or grades a name per inner build. Reading the code, the derivation already accepts an evaluation made under a TargetFramework global, so what is missing is the list of inner builds, the grading and the census; the issue cites TypeEquality and 4 of 24 corpus projects. Root cause: crates/msbuild/src/fsc.rs::decide stops at NameDecline::OuterBuild, and fsc.rs has no function that turns an outer evaluation into the inner builds to evaluate. crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs::lay_out always writes a single TargetFramework, so no inner build is ever graded. The per-inner-build derivation may pass as soon as the test is written; if so this is a small helper plus a test gap, not a rule change. Restoring net8.0 needs its targeting pack from the devshell's feed; crates/lsp/tests/all/reference_set_msbuild_diff.rs:939 already builds a net10.0;net8.0 project, so follow its set-up. A conditional AssemblyName per framework still declines (Conditional, #993), so don't expect names that differ by framework. The LSP already evaluates the chosen inner build under a TargetFramework global (crates/lsp/src/tfm_policy.rs), so a consumer needs no more than this. Nothing outside crates/msbuild calls the derivation yet.
- crates/msbuild/src/fsc.rs:2097 if parsed.is_outer_build() != Some(false) { return Err(NameDecline::OuterBuild) }
- crates/msbuild/src/fsc.rs:276 ("TargetFramework", Grammar::Framework) is allowed, and globals are checked against the same list at fsc.rs:2172
- crates/msbuild/src/lib.rs:1101 NUGET_GUARDS admits '$(TargetFramework)' == 'x', the condition NuGet writes for a multi-targeted project
- crates/oracle-harness/src/msbuild_oracle.rs:319 a multi-targeted project's inner builds differ by TargetFramework
- crates/msbuild/tests/all/fsc_name_census.rs:194 fact("multi-targeting (outer build)", "")
