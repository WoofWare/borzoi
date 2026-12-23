# Which SDK and global.json the resolver accepts, and the graders for it

Stack `msbuild-sdk-pick`. Branch: `claude/night/msbuild-sdk-pick`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** These all concern the pick made in sdk_resolver.rs and sdk_resolver/global_json.rs. 1269 and 1272 both edit the rule and message for an sdk.version pin. 1311 and 1264 share global_json_host_field_diff.rs. 1267, 1271 and 1274 share grade_directory_names and PINS in sdk_directory_probe_diff.rs, and 1269's host row goes in that same constant. Product fixes come first, then the graders that can pass while wrong, then the message. The host rows need the .NET 11 root in BORZOI_DOTNET_ROOT_SDK11.

**Watch out for:**

- PR 1795 rewrites Parser::skip_ws, the Parser struct, parse_strict_json and read_workload_settings in global_json.rs, and many functions of workloads.rs. This stack edits none of those; auto_import_folders is not in its diff.
- Foundation 1300 stage S10 rewrites resolve_sdk_in in sdk_resolver.rs, and S4 rewrites resolve_across_roots in the LSP. Stay out of both.
- PR 1243 (parked) touches sdk_resolver/tests.rs and evaluator.rs. 1235's fix at the resolver avoids the entry points it changes.
- Stack msbuild-graders edits same_entry in global_json.rs and global_json_lookup_diff.rs, which nothing here touches.
- Stack msbuild-evaluator-reads edits only a doc comment in sdk_resolver.rs.

## 1. A pin with a prerelease number we don't model is refused

Issue: [1269](https://github.com/WoofWare/borzoi/issues/1269). Size S. Value: wrong answer contrived.

**Claim.** parse_global_json accepts an sdk.version pin only if every numeric prerelease identifier in it is one modelled_version_number admits (ASCII digits, no leading zero, at most i32::MAX); any other gives UnmodelledVersion. So a pin is accepted exactly when modelled_version accepts the same text and its feature band is at least 1.

**First test.** In crates/msbuild/src/sdk_resolver/global_json/tests.rs (pure Rust), parse {"sdk":{"version":"11.0.100-rc.4294967297","rollForward":"latestPatch"}}. Today it returns Ok with that pin; it must return UnmodelledVersion. With 11.0.100-rc.10 installed, running_sdk_dir then says VersionNotSatisfied, while hostfxr wraps the identifier to 1 and selects rc.10 (codex confirmed this against the host, per the issue; hostfxr's source agrees). Also assert that rc.2147483647 and rc.4294967297a are accepted and rc.2147483648 is refused, and add a property test that a pin is accepted exactly when modelled_version accepts it and its feature band is at least 1.

**Files.** `crates/msbuild/src/sdk_resolver.rs`, `crates/msbuild/src/sdk_resolver/global_json.rs`, `crates/msbuild/src/sdk_resolver/global_json/tests.rs`

**Suites.** borzoi-msbuild, borzoi

**Note.** Move the numeric-identifier check of `modelled_version` into a helper both callers use. Do not call `modelled_version` from the pin path: it collects the parts into a Vec, which review of #1266 rejected for allocating per dot. Leave the host's row for this pin to 1274 above, once 1271 has given each pin a stated verdict. One claim in the issue does not hold: an exact pin cannot select a wrapped identifier, because hostfxr looks for the exact directory by its text.

**What the first reader found on 1269.** parse_sdk_block applies modelled_version_number only to the three numeric parts and leaves the prerelease to SdkVersion::parse, which does not bound numeric identifiers. An SDK directory of the same spelling is already declined, so the pin side is the only hole. The wrong 'no installed version satisfies' reaches the user, because the LSP's hostfxr cross-check runs only after a pick is found. Root cause: crates/msbuild/src/sdk_resolver/global_json.rs::parse_sdk_block does not check the prerelease's numeric identifiers, while crates/msbuild/src/sdk_resolver.rs::modelled_version does. Move that check into a helper both call. Do not call modelled_version from the pin path: it collects the parts into a Vec, which round 2 of #1266 rejected for allocating per dot. To grade against the host, add this pin to PINS in sdk_directory_probe_diff, whose ORDINARY directories already hold 11.0.100-rc.10; before the fix the grid reports 'we find none, hostfxr runs 11.0.100-rc.10'. That edit touches the constant 1271 and 1274 change, so merge after them or leave the grid row to that branch. One claim in the issue does not hold: an exact pin cannot select a wrapped identifier, because hostfxr looks for the exact directory by its text. A wrong selection by running_sdk_dir is possible under `feature`: with 11.0.100-rc.10 and 11.0.200 installed, my reading of the source is that we pick 11.0.200 and the host picks rc.10. The LSP's cross-check would decline that one.
- crates/msbuild/src/sdk_resolver/global_json.rs:473: || !numeric_part.split('.').all(super::modelled_version_number)
- crates/msbuild/src/sdk_resolver.rs:433: let numeric_identifiers_modelled = prerelease.is_none_or(|prerelease| { (directory names only)
- crates/lsp/src/sdk_discovery.rs:869: let picked = running_sdk_dir(root, Some(&self.spec), observer)?; (returns before self.confirm on line 871)
- dotnet-runtime v10.0.0 src/native/corehost/hostmisc/utils.cpp try_stou: *num = std::stoul(str); (num is `unsigned`, so the value wraps at 2^32)

## 2. A global.json hostfxr's parser would refuse is refused

Issue: [1311](https://github.com/WoofWare/borzoi/issues/1311). Size S. Value: wrong answer contrived.

**Claim.** parse_global_json returns an error, so discovery declines, for every document whose numbers, whitespace or NUL bytes fall outside a stated domain that rapidjson accepts. The domain: every number's integer-digit count plus its positive exponent is at most 300, and the text holds no form feed and no raw NUL anywhere, comments included. Any other document declines, including some the host would take.

**First test.** A unit test in crates/msbuild/src/sdk_resolver/global_json/tests.rs: parse_global_json on {"sdk":{"version":"10.0.112","rollForward":"disable"},"x":1e400} must be Err. Today it is Ok with the pin. The issue measured the host: dotnet msbuild ignores the file and runs 10.0.401 instead of 10.0.112. Add 0e400, a 400-digit integer and a form feed between tokens, whose rejection is inferred from rapidjson's source, and controls just inside the bound.

**Files.** `crates/msbuild/src/sdk_resolver/global_json.rs`, `crates/msbuild/src/sdk_resolver/global_json/tests.rs`, `crates/msbuild/tests/all/global_json_host_field_diff.rs`

**Suites.** borzoi-msbuild, borzoi

**Note.** Do not edit `Parser::skip_ws` or add fields to `Parser`: PR 1795 rewrites both. Refuse the form feed and the NUL by looking at the raw text at the top of `parse_global_json`, before comments are stripped, and put the size bound in `parse_number`. `parse_strict_json` shares `parse_number`; it may be stricter than its own reference, so the bound can apply there too without a flag. Do not test for f64 infinity: rapidjson rejects 0e400, which Rust parses as 0.

For the host rows, `grade()` wraps every case as {"sdk":{...}}, so it needs a way to take a whole document; run the new cases with Declines::Allowed. The ticket also asked for an LSP test of VersionNotSatisfied. Leave it out: foundation 1300 rewrites resolve_across_roots and its fixtures.

**What the first reader found on 1311.** The host JSON parser still accepts any number and reads the pin beside it, where hostfxr discards the whole file. Where our pick differs from hostfxr's, the merged cross-check now declines, but a pin that no installed SDK satisfies never reaches the cross-check. So we publish 'no version satisfying' for a project whose build runs the newest SDK. Refusing such a document is a small decline and does not model hostfxr further. Root cause: crates/msbuild/src/sdk_resolver/global_json.rs::Parser::parse_number checks a number's grammar but not its size, and Parser::skip_ws takes a form feed as whitespace. parse_global_json therefore accepts documents hostfxr's rapidjson rejects whole. Do not test for f64 infinity: rapidjson rejects 0e400, which Rust parses as 0, because it bounds the exponent before computing the value. The 300 bound is a conservative domain, so nothing near the limit needs modelling. parse_strict_json shares this Parser for workload manifests, which System.Text.Json reads: put the new rules behind a parser flag, or accept the extra declines there knowingly. For the grading, grade() in global_json_host_field_diff wraps every case as {"sdk":{...}}, so it needs a way to take a whole document. Run the new cases with Declines::Allowed. The test the issue names, sdk_host_check::a_global_json_the_host_reads_apart_declines, is not on main. The unconfirmed VersionNotSatisfied is the wider gap; #1303 is about certifying those outcomes and is not settled by this.
- crates/msbuild/src/sdk_resolver/global_json.rs parse_number: 'Validate (but don't decode) a JSON number', no magnitude check
- crates/msbuild/src/sdk_resolver/global_json.rs:945 skip_ws uses 'b.is_ascii_whitespace()', which also skips a form feed
- crates/lsp/src/sdk_discovery.rs resolve_picking: 'running_sdk_dir(root, Some(&self.spec), observer)?' returns before 'self.confirm(root, &picked, observer)?'
- crates/lsp/src/sdk_discovery.rs resolve_across_roots: 'With no root picked, hostfxr runs no SDK' returns VersionNotSatisfied without asking hostfxr
- dotnet-runtime src/native/external/rapidjson/reader.h:1667-1671 'int maxExp = 308 - expFrac; ... kParseErrorNumberTooBig'
- dotnet-runtime src/native/external/rapidjson/reader.h:271 SkipWhitespace takes only space, \n, \r, \t

## 3. A NuGet package or workload pack can't pass for the running SDK

Issue: [1235](https://github.com/WoofWare/borzoi/issues/1235). Size S. Value: wrong answer contrived.

**Claim.** Every SDK root this crate's resolver returns that has the canonical toolset shape (`.../sdk/<x>/Sdks/<y>/Sdk`, in any letter case) lies in the running SDK's own version directory. A NuGet package or workload pack whose directory has that shape is declined as UnsupportedLayout, so no toolset name is seeded from it.

**First test.** Pure Rust, in crates/msbuild/src/sdk_resolver/tests.rs. With `packages = tmp/other/sdk/10.0.100`, call install_sdk_nuget_cased(packages, "1.0.0", "Sdks", "Sdk"), then locate_dotnet_sdk(empty dotnet root, Some(packages), "Sdks/1.0.0", None, None, observer). Today it returns Ok with root `other/sdk/10.0.100/sdks/1.0.0/Sdk`, for which dotnet_sdk_version_dir gives `other/sdk/10.0.100`. Expect Err(UnsupportedLayout). MSBuild would serve the package and keep MSBuildToolsPath at the directory of the MSBuild that runs; that is inferred from how the repo documents the toolset seeds, not from a run.

**Files.** `crates/msbuild/src/sdk_resolver.rs`, `crates/msbuild/src/sdk_resolver/workloads.rs`, `crates/msbuild/src/sdk_resolver/tests.rs`, `crates/msbuild/src/lib.rs`

**Suites.** borzoi-msbuild, borzoi

**Note.** Put the check in `nuget_served`, which the NuGet branches go through, and the same check in `workloads::auto_import_folders`, whose roots are `<dotnet>/packs/<id>/<version>/Sdk` and collide when the pack is called `Sdks` and the dotnet root directory is called `sdk`. Ask `evaluator::dotnet_sdk_version_dir` and don't change it. Passing the running SDK's directory to the walk instead would touch over a hundred fixtures and conflict with PR 1243. State on SdkPaths::root that a caller's own resolver must return that shape only for the running SDK. Then vary the packages folder's spelling and the package name in a small generated test, asserting that a returned root of that shape is always under the running directory; a new generator needs its row in boundaries.tsv. Issue 1296 is a different defect in the seeds and is not covered.

**What the first reader found on 1235.** The walk still takes any SDK root spelt `.../sdk/<x>/Sdks/<y>/Sdk`, in any letter case, as the running toolset, and seeds the reserved toolset names from it. The resolver can return such a root from a NuGet packages folder: a package named `Sdks` in a folder `<...>/sdk/<x>` gives exactly that path. If it is the first SDK resolved, MSBuildToolsPath and the rest are committed as the packages folder. Root cause: crates/msbuild/src/sdk_resolver.rs::serve returns a NuGet package's root without checking that it cannot be mistaken for the running SDK's layout, while crates/msbuild/src/evaluator.rs::dotnet_sdk_version_dir treats that shape as proof of the running toolset. The issue suggests passing the running SDK's directory to the walk instead. That needs a new field on SdkPaths, which is built literally in over a hundred test fixtures, and it would conflict heavily with open PR 1243, which adds a toolset resolver parameter to the same entry points. Declining at the resolver meets the same soundness goal, loses only a package named `Sdks` in such a folder, and also protects the three other readers of the shape (fsc::resolved_sdk_version, the auto-response file search, and the installed-manifests root). Apply the same check to workloads::auto_import_folders, whose roots are `<dotnet>/packs/<id>/<version>/Sdk` and collide when the pack is called `Sdks` and the dotnet root directory is called `sdk`. State on SdkPaths::root that a caller's own resolver must return that shape only for the running SDK; the decoy-SDK tests rely on it. Then vary the packages folder's spelling and the package name in a small generated test, asserting that a returned root of that shape is always under the running directory. Issue 1296 (the version read off a linked directory's real name) is a different defect in the same function and is not covered.
- crates/msbuild/src/evaluator.rs:5963 dotnet_sdk_version_dir compares only the names `Sdk`, `Sdks` and `sdk`, with eq_ignore_ascii_case
- crates/msbuild/src/evaluator.rs:2133 note_sdk_tolerance: `let version_dir = dotnet_sdk_version_dir(root);` then `self.seed_toolset_properties(version_dir)`
- crates/msbuild/src/sdk_resolver.rs:345 serve's NuGet branch: `nuget_served(nuget_candidates[idx].1.clone(), observer).map(sdk_paths)` with no check of the shape
- crates/msbuild/src/sdk_resolver.rs:546 `let id = sdk_name.to_ascii_lowercase(); let pkg_dir = nuget_packages_dir.join(&id);`
- crates/msbuild/src/fsc.rs:1968 and crates/msbuild/src/lib.rs:1966 read the running SDK off the same shape

## 4. The host's verdict on a global.json is read from its own trace lines

Issue: [1264](https://github.com/WoofWare/borzoi/issues/1264). Size S. Value: test gap.

**Claim.** For every global.json the sweep writes, host_runs reports `accepted` from a trace line hostfxr writes before it echoes any of the file's text, so no sdk.version or errorMessage text can change the verdict. Covered set: the grid's cases plus each of the three trace markers (RESOLVED, NO_SDK, DISCARDED) on the second line of an errorMessage and of an sdk.version, with `"paths":[]` and with the pin. A trace holding neither deciding line fails the oracle.

**First test.** In `cases()` of global_json_host_field_diff, extend the errorMessage marker loop with the block `"paths":[],"errorMessage":"first\nIgnoring SDK settings in global.json"`. It is graded by each_sdk_field_is_honoured_exactly_when_the_host_honours_it with Declines::Forbidden. Today the oracle reads the file as discarded while we return Selected(None), so the test fails with 'the host discards the file's settings (and runs None), we make Selected(None)'. The host really takes the settings and resolves no SDK (codex confirmed this on the .NET 11 host, per the issue; hostfxr's source agrees). Keep a_forged_trace_line_in_the_pin_is_no_host_verdict passing and add second-line markers for sdk.version there.

**Files.** `crates/msbuild/tests/all/global_json_host_field_diff.rs`

**Suites.** borzoi-msbuild

**Note.** From hostfxr's source: a discarded file always traces `Invalid global.json [<our path>]:` before any echoed value, and a file whose settings are used traces `Resolving SDKs with version = '` first. Whichever of those line starts comes first decides `accepted`, and `pick` is the first outcome line after it for an accepted file. The two line starts were read, not observed, so print one trace first. A version with feature band 0 traces no `Invalid global.json` line and its settings are used. Split the reader into a function over trace text and feed it fixed traces, so the rule is also held in pure Rust; without .NET that is the part that can be finished.

**What the first reader found on 1264.** host_runs still decides `accepted` by looking for a line starting with the discard notice anywhere in hostfxr's trace. An errorMessage printed after the outcome can forge that line, and the file's own comment admits this can hide an over-decline. A harness that can pass while its property fails is in scope under AGENTS.md, and the grid has no multi-line case. Root cause: crates/msbuild/tests/all/global_json_host_field_diff.rs::host_runs scans the whole trace for DISCARDED, including lines that came from the file. From hostfxr's source: a discarded file always traces `Invalid global.json [<our path>]:` before any echoed value, and a file whose settings are used traces `Resolving SDKs with version = '` first, with errorMessage printed only after that. So whichever of those two line starts comes first in the trace is the host's own and decides `accepted`. `pick` should then be the first outcome line after the `Resolving SDKs` line for an accepted file. Needs BORZOI_DOTNET_ROOT_SDK11 from the devshell. A version with feature band 0 sets the host's `__invalid_data_no_fallback` state: it traces no `Invalid global.json` line and its settings are used, which is what the present rule also reports. The two line starts were read from source and not observed in a real trace, so print one trace first. The reader can also be checked in pure Rust by splitting it into a function over trace text and feeding it fixed traces.
- crates/msbuild/tests/all/global_json_host_field_diff.rs:169: let accepted = !lines.iter().any(|line| line.starts_with(DISCARDED));
- crates/msbuild/tests/all/global_json_host_field_diff.rs:371: for companions in [r#""paths":[]"#.to_owned(), ... (each marker stands only at the start of the message)
- dotnet-runtime v10.0.0 and v11.0.0-rc.1 src/native/corehost/fxr/sdk_resolver.cpp:250: trace::verbose(_X("Invalid global.json [%s]:\n  %s") ..., printed before any text from the file
- dotnet-runtime v10.0.0 and v11.0.0-rc.1 src/native/corehost/fxr/sdk_resolver.cpp:56: _X("Resolving SDKs with version = '%s' ..."), printed after the file is parsed and before any errorMessage

## 5. A stray SDK directory's name can't forge the host's outcome

Issue: [1267](https://github.com/WoofWare/borzoi/issues/1267). Size S. Value: test gap.

**Claim.** hostfxr_resolved_sdk reports an abort only where the child was killed by SIGABRT and its standard error names std::out_of_range, and otherwise reads the outcome from host-written lines. So a stray SDK directory whose name spells one of the oracle's markers (the abort text, the resolution line, either no-SDK line) does not change what the oracle reports.

**First test.** In grade_directory_names, add stray names that spell the markers, first `std::out_of_range`, so the ordinary test the_sdk_directory_hostfxr_runs_is_the_one_we_select draws it under the pin `{}`. Today it fails with 'we select 11.0.100-rc.10, hostfxr runs None', because the name has no digit, our resolver passes over it and commits, and the oracle misreads the trace. hostfxr really resolves 11.0.100-rc.10 (codex confirmed the trace, per the issue; the source agrees).

**Files.** `crates/msbuild/tests/all/sdk_directory_probe_diff.rs`

**Suites.** borzoi-msbuild

**Note.** Test `status.signal() == Some(SIGABRT)` plus the stderr text first. Then take a no-SDK answer from stderr, and otherwise the last trace line that starts `SDK path resolved to [`: directory names are echoed before the real outcome, so a name holding a line break can only forge an earlier one. The names already in the grid with a part past 2^64 are the regression for the genuine abort, so they must still read as None. Keep the abort branch while the default root is SDK 10.

**What the first reader found on 1267.** hostfxr_resolved_sdk still treats any trace or stderr line containing `std::out_of_range` as an abort, and hostfxr traces directory names. A stray directory of that name is therefore read as 'no SDK', and a wrong NotFound from our resolver would pass. The code comment records the hole and no generated name reaches it. Root cause: crates/msbuild/tests/all/sdk_directory_probe_diff.rs::hostfxr_resolved_sdk searches the trace and stderr together for the first marker, and matches the abort marker with `contains`, never looking at output.status. Test `status.signal() == Some(SIGABRT)` plus the stderr text first. Then take a no-SDK answer from stderr, and otherwise the last line of the trace that starts `SDK path resolved to [` (directory names are echoed before the real outcome, so a name holding a line break can only forge an earlier one). Same file as 1271 and 1274: put the three on one branch. The names already in the grid with a part past 2^64 are the regression for the genuine abort, so they must still read as None. In the .NET 11 rc.1 source, version parsing goes through c_fx_ver, which uses strtoul and does not throw, so this abort goes away once the default DOTNET_ROOT moves to 11; keep the abort branch while the default root is SDK 10. On macOS and Linux a colon and a line break are legal in a directory name.
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:770: const HOST_ABORT: &str = "std::out_of_range";
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:803: || line.contains(HOST_ABORT)
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:799: .chain(stderr.lines())
- dotnet-runtime src/native/corehost/fxr/sdk_info.cpp: trace::verbose(_X("Ignoring invalid version [%s]"), version_str.c_str());
- dotnet-runtime v10.0.0 src/native/corehost/hostmisc/utils.cpp try_stou: *num = std::stoul(str);

## 6. Each pin in the SDK directory grid states whether we model it

Issue: [1271](https://github.com/WoofWare/borzoi/issues/1271). Size S. Value: test gap.

**Claim.** Each pin of the SDK directory grid states whether discovery models it. The grid fails if parse_global_json disagrees with that statement, and the canonical base name must commit under every pin stated as modelled.

**First test.** In sdk_directory_probe_diff, make PINS a list of (text, modelled) pairs and add a small pure Rust test that parse_global_json(text).is_ok() equals `modelled` for each pin (true for the first four, false for 11.0.100-RC.10); use the flag in place of the is_err() skip in grade_directory_names. The new test passes on today's code, so show it works by mutation: make parse_global_json refuse `{}`. Today the_sdk_directory_hostfxr_runs_is_the_one_we_select stays green under that mutation; afterwards both tests must fail.

**Files.** `crates/msbuild/tests/all/sdk_directory_probe_diff.rs`

**Suites.** borzoi-msbuild

**Note.** The parse test needs no .NET; the grid does. Update the comment above the must-commit loop, which cites this issue. Do this before 1274, which adds pins to the list.

**What the first reader found on 1271.** grade_directory_names still skips, in its must-commit check, any pin that parse_global_json refuses. If the parser began refusing `{}`, the ordinary grid would grade no selection and pass. Unit tests hold the parser separately, so this is a cheap clean-up of a harness that can pass without testing anything. Root cause: crates/msbuild/tests/all/sdk_directory_probe_diff.rs::grade_directory_names asks parse_global_json, part of what it grades, which pins to require a commit under. PINS carries no expected verdict. Same file and same constant as 1274, and the same file as 1267: do the three on one branch. The parse test needs no .NET; the grid does. Update the comment above the must-commit loop, which cites this issue.
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:1127: if borzoi_msbuild::parse_global_json(pin).is_err() { continue; }
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:921: const PINS: [&str; 5] = [
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:968: grade_directory_names(&["11.0.100"], &[PINS[0], PINS[4]]);

## 7. The upper-case check on SDK directory names is held by a test

Issue: [1274](https://github.com/WoofWare/borzoi/issues/1274). Size S. Value: test gap.

**Claim.** Removing the upper-case prerelease check from modelled_version alone fails a pure Rust unit test on every platform, and fails the SDK directory grid on a case-insensitive volume. The input covered is an SDK directory `11.0.100-RC.1` under no pin and under the exact pin `11.0.100-rc.1`.

**First test.** Add "11.0.100-RC.1" to the stray names of a_counted_sdk_directory_of_an_unmodelled_name_declines in crates/msbuild/src/sdk_resolver/tests.rs. It passes today, so check it by mutation: with `|| uppercase_prerelease(text)` removed from modelled_version, that directory resolves instead of giving UnsupportedLayout, and the test must fail. Then add the pin {"sdk":{"version":"11.0.100-rc.1","rollForward":"disable"}} to PINS, stated as modelled, and to the ordinary grid.

**Files.** `crates/msbuild/src/sdk_resolver/tests.rs`, `crates/msbuild/tests/all/sdk_directory_probe_diff.rs`

**Suites.** borzoi-msbuild

**Note.** The grid half can fail only on a case-insensitive volume, so on Linux say in the commit that its mutation was not run. The unit row is what holds everywhere. In the same commit add 1269's pin, 11.0.100-rc.4294967297 with rollForward latestPatch, stated as not modelled. Each pin adds about a fifth to the ignored grid's host launches.

**What the first reader found on 1274.** The grid's only prerelease pin is upper case, which the parser declines before the directory listing is read. The directory-side check in modelled_version is therefore never graded on its own. No pure Rust test covers it either: the unit test for unmodelled directory names has no upper-case prerelease, so deleting the check should leave every test green. Root cause: A coverage gap, not a product bug. crates/msbuild/tests/all/sdk_directory_probe_diff.rs::PINS has no lower-case prerelease pin, and crates/msbuild/src/sdk_resolver/tests.rs::a_counted_sdk_directory_of_an_unmodelled_name_declines has no upper-case prerelease name. Linux CI cannot fail the grid half: on a case-sensitive volume hostfxr finds no match either, so both sides say none. That is why the unit row matters. The grid half's mutation needs a macOS devshell. The new pin adds about a fifth to the ignored grid's host launches. Same file and constant as 1271: do them together, with 1267. The pin-side check has no unit test either; 1272's test covers it.
- crates/msbuild/tests/all/sdk_directory_probe_diff.rs:928: r#"{"sdk":{"version":"11.0.100-RC.10","rollForward":"disable"}}"#,
- crates/msbuild/src/sdk_resolver.rs:439: if !numeric_identifiers_modelled || uppercase_prerelease(text) {
- crates/msbuild/src/sdk_resolver/tests.rs:371: for stray in ["SDK2", "08.0.401", "9.0", "10.0.100+local.1", "1.0.0.1"] {
- crates/oracle-harness/src/version_spelling.rs: "-RC.1", among the suffixes spellings() draws

## 8. The refusal of a pin states every rule it applies

Issue: [1272](https://github.com/WoofWare/borzoi/issues/1272). Size S. Value: cleanup.

**Claim.** The text of GlobalJsonError::UnmodelledVersion states every rule parse_sdk_block applies to sdk.version, including that a prerelease must be lower case and that the number rules also cover numeric prerelease identifiers. Which pins are accepted does not change.

**First test.** In crates/msbuild/src/sdk_resolver/global_json/tests.rs, parse {"sdk":{"version":"11.0.100-RC.10"}}, assert the error is UnmodelledVersion("11.0.100-RC.10"), and assert its to_string() says the prerelease must be lower case. Today the message is 'reads major.minor.patch[-prerelease], each number without a sign or leading zero and at most 2147483647, with a patch of at least 100', so the last assertion fails. No reference tool is involved: this is our own wording.

**Files.** `crates/msbuild/src/sdk_resolver/global_json.rs`, `crates/msbuild/src/sdk_resolver/global_json/tests.rs`

**Suites.** borzoi-msbuild, borzoi

**Note.** Update the variant's doc comment as well. The clause about numeric prerelease identifiers is true only once 1269 is in; if 1269 was skipped, leave it out. No other file under crates/ quotes the message.

**What the first reader found on 1272.** parse_sdk_block refuses a pin whose prerelease has an upper-case letter, but returns the same UnmodelledVersion error, whose message lists only the number and patch rules. The pin 11.0.100-RC.10 meets every condition the message states, so the user cannot tell why it was refused. Root cause: crates/msbuild/src/sdk_resolver/global_json.rs, `impl Display for GlobalJsonError`: the UnmodelledVersion arm, and the variant's doc comment, omit the uppercase_prerelease rule that parse_sdk_block applies. Do it on one branch with 1269, which edits the same function. After 1269 the message should also say that the number rules cover numeric prerelease identifiers. No other file under crates/ quotes the message text.
- crates/msbuild/src/sdk_resolver/global_json.rs:481: if super::uppercase_prerelease(s) { return Err(unmodelled()); }
- crates/msbuild/src/sdk_resolver/global_json.rs:212: major.minor.patch[-prerelease], each number without a sign or leading zero \
