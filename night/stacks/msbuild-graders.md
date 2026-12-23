# msbuild tests that can pass while wrong, or fail at random

Stack `msbuild-graders`. Branch: `claude/night/msbuild-graders`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** No product behaviour changes here. 1227, 980 and 1027 edit separate parts of the shared tests/all/common/mod.rs, and 1148 and 1046 both add cases to hidden_content_readers.rs. The flaky test comes first because it can fail any session's run, then the harnesses that can pass a wrong answer, then missing coverage.

**Watch out for:**

- Foundation 1779 adds a type to tests/all/common/mod.rs early on, and in a late stage removes the Throws arm of check_expand_certain_implies_exact. 1227 changes only which oracle method that function calls. 1779 also edits hidden_content_readers.rs; the two tests here are new functions at its end.
- The Compile-list stage of foundation 1121 edits run_diff in fsproj_msbuild_diff.rs to read the Compile list as a verdict. 1230 changes only the define comparison there, so expect a small conflict.
- Foundation 1781 edits package tests in src/tests.rs, not the proptest 1472 changes.
- PR 1787 changes one row of property_expr_diff.rs and adds a harness that calls Oracle::expand.
- Stack msbuild-evaluator-reads adds corners to hand_picked_corners in property_expr_diff.rs; stack msbuild-sdk-pick edits other functions of global_json.rs.

## 1. The property-group placement test no longer fails on `nan`

Issue: [1472](https://github.com/WoofWare/borzoi/issues/1472). Size S. Value: test gap.

**Claim.** For every value matching `[A-Za-z][A-Za-z0-9]{0,8}` and both item shapes, the two property-group placements evaluate alike, and the property-first layout yields the item exactly when the include form is used or the value is not `nan` in some casing. Test-only change; no evaluator behaviour moves.

**First test.** In crates/msbuild/src/tests.rs, `item_evaluation_is_invariant_under_property_group_placement`: move the property into a plain helper and call it with value = "nan", use_condition = true. Today it panics on `!before.items.is_empty()`. Our evaluator yields no item in either layout, and MSBuild also yields none (measured on four SDKs, issue comment). Replace the assertion with: items.len() == 1 unless use_condition && value.eq_ignore_ascii_case("nan"), when it is 0.

**Files.** `crates/msbuild/src/tests.rs`, `crates/msbuild/proptest-regressions/tests.txt`

**Suites.** borzoi-msbuild

**Note.** Run with a filter: cargo test -p borzoi-msbuild --lib item_evaluation_is_invariant. Keep the fixed `nan` test beside the property, and also append the issue's line `cc 8c67fece6b7c50eea4e5d7dd08ccbf2344e33af1ad2a82c70c49b27a3ad3081b` to the regressions file. Do not narrow the generator. `Infinity` fits it (8 letters) but falls to string equality and compares true, so it needs no exception.

**What the first reader found on 1472.** The proptest is unchanged and still asserts that the item survives for every generated value, but its generator can draw `nan` in any case. Our evaluator answers `'nan' == 'nan'` with false, as MSBuild does (confirmed on four SDKs in the issue's comment), so the test is wrong and the product is right. It can fail any run at random. Root cause: crates/msbuild/src/tests.rs::item_evaluation_is_invariant_under_property_group_placement: its last assertion assumes every generated string compares equal to itself in a Condition, which is false for a NaN spelling. Run with a filter: cargo test -p borzoi-msbuild --lib item_evaluation_is_invariant. Keep the placement comparison as it is, and do not narrow the generator, so `nan` stays covered. Also move the property into a plain helper and add a fixed `nan` test, so the case does not depend on the regression seed staying valid. `Infinity` fits the generator (8 letters) but falls to string equality and compares true, so it needs no exception.
- crates/msbuild/src/tests.rs:10635 value in "[A-Za-z][A-Za-z0-9]{0,8}"
- crates/msbuild/src/tests.rs:10658 prop_assert!(!before.items.is_empty());
- crates/msbuild/src/condition.rs:2808 "NaN equals nothing, itself included."
- crates/msbuild/src/condition.rs:2840 if unsigned.eq_ignore_ascii_case("nan") { return Ok(Some(f64::NAN)); }
- issue comment 2026-12-12: SDKs 8.0.425, 10.0.112, 10.0.401 and 11.0.100-rc.1 all omit the nan item in both layouts

## 2. A certain define list must equal MSBuild's, whatever the diagnostics

Issue: [1230](https://github.com/WoofWare/borzoi/issues/1230). Size S. Value: test gap.

**Claim.** In `fsproj_msbuild_diff`, a `Verdict::Certain` define list must equal MSBuild's evaluated `$(DefineConstants)` list, in order and with duplicates, whatever diagnostics the project raised. An `Unknown` list makes no claim, and only the existing subset rule applies to it.

**First test.** In crates/msbuild/tests/all/fsproj_msbuild_diff.rs, split the comparison into a function that returns a `Result`, and unit-test it with no MSBuild: a certain list `["A"]`, MSBuild's raw value `A;B`, and one `UndefinedProperty` diagnostic for an unrelated name. Today that input takes the subset branch and passes; it must be an error. The expected answer follows from certain-implies-exact, with no oracle call.

**Files.** `crates/msbuild/tests/all/fsproj_msbuild_diff.rs`

**Suites.** borzoi-msbuild

**Note.** Also move the direct call in `multi_tfm_seeded_target_framework_matches_msbuild`, which already holds a `Certain` list but still passes the diagnostics. `run_diff` parses with no SDK resolver, so its F# compiler projects probably come out `Unknown` through hidden content; where .NET is available, print or pin which fixtures are certain, so the equality rule is visibly exercised. Leave `compare_kind`'s use of `has_substitution_diagnostic` alone. Change the reason on the `#[expect(clippy::disallowed_methods)]` if the subset rule keeps reading `best_guess`.

**What the first reader found on 1230.** `compare_define_constants` still relaxes to a multiset subset when any property in the project raised a substitution diagnostic, and it is never told whether the list is certain. A short certain list therefore passes, and the call site carries an `#[expect]` naming this issue. Root cause: crates/msbuild/tests/all/fsproj_msbuild_diff.rs::compare_define_constants takes a bare list and the project's diagnostics instead of the verdict, and `run_diff` hands it `best_guess().define_constants`. Also move the direct call in `multi_tfm_seeded_target_framework_matches_msbuild`, which already holds a `Certain` list but still passes the diagnostics. `run_diff` parses with no SDK resolver, so its F# compiler projects probably come out `Unknown` through hidden content; confirm that when .NET is available, and print or pin which fixtures are certain so the equality rule is visibly exercised. Leave `compare_kind`'s use of `has_substitution_diagnostic` alone: it excuses only paths that neither side can canonicalise. The reason on the `#[expect(clippy::disallowed_methods)]` must change if the subset rule keeps reading `best_guess`.
- crates/msbuild/tests/all/fsproj_msbuild_diff.rs:645 if has_substitution_diagnostic(diagnostics) {
- crates/msbuild/tests/all/fsproj_msbuild_diff.rs:548 The walk's own values are graded under `compare_define_constants`' substitution rule, whatever the verdict (#1230)
- crates/msbuild/tests/all/fsproj_msbuild_diff.rs:843 fn has_substitution_diagnostic (any UndefinedProperty, whichever property)
- crates/msbuild/src/lib.rs:1502 pub fn define_constants(&self) -> Verdict<...> (the verdict to grade by)

## 3. The expand sweeps hand MSBuild the value our table holds

Issue: [1227](https://github.com/WoofWare/borzoi/issues/1227). Size S. Value: test gap.

**Claim.** A new test-side oracle method, say `Oracle::expand_held`, hands MSBuild each property as an already-evaluated value in the escaped domain, which is what `PropertyMap` holds: a `$` in it reaches MSBuild as text, never as an expression. property_expr_diff, version_to_string_diff, path_split_diff and `check_expand_certain_implies_exact` use it. `Oracle::expand` keeps its present meaning, a property written as a document writes it, and says so. The value under test and the `eval` op are not covered.

**First test.** New test in `property_expr_diff` (tests/all): with V = `a$(NoSuch)b`, expanding `|$(V)|` through the method that sweep uses must equal what `substitute` gives on a PropertyMap holding the same text, `|a$(NoSuch)b|`. Today the oracle answers `|ab|`, because MSBuild evaluated V's body. The expected answer is inferred from MSBuild's escaping rules (`%24` is stored escaped and decoded at the leaf) and from path_split_diff already relying on it. Then remove the SelfSetProperty and ReadsTheBuild exclusions from both sweeps, so their census manifests fail until regenerated.

**Files.** `crates/msbuild/tests/all/common/mod.rs`, `crates/msbuild/tests/all/property_expr_diff.rs`, `crates/msbuild/tests/all/version_to_string_diff.rs`, `crates/msbuild/tests/all/path_split_diff.rs`, `crates/msbuild/tests/manifests/hostile/version_to_string.txt`, `crates/msbuild/tests/manifests/hostile/path_split.txt`

**Suites.** borzoi-msbuild, borzoi-oracle-harness

**Note.** The ticket changed `Oracle::expand` itself, which would also change what rejection_generative_diff.rs asks; that caller wants the value as a document writes it, and foundation 1779 rewrites the file tonight. A second method leaves the file alone. Respell only `$`, as `%24`, on the Rust side, so no F# changes. Do not escape `%`: generators send `%20` and `%2520` as escaped text on purpose. Remove path_split's own `%24(` workaround in the same change. If an un-excluded value makes path_split's must-commit reference fail because the walk declines a raw `$(`, narrow the reference domain: that is a decline, not a wrong answer. PR 1787 adds version_compare_to_diff.rs, which calls `expand`; name it in the commit as a caller to move later.

**What the first reader found on 1227.** The expand op still writes each caller property as a raw property body, so MSBuild evaluates a `$(…)` in the value while the Rust side inserts the same text into a PropertyMap unevaluated. Two sweeps (version_to_string_diff and path_split_diff) exclude whole hostile dimensions because of it, and path_split also hand-spells `$(` as `%24(` for names. No foundation deletes either sweep. Root cause: `tools/msbuild-condition-oracle/Program.fs::expandStubXml` renders a property as an evaluated body, and `crates/msbuild/tests/all/common/mod.rs::Oracle::expand` passes the PropertyMap text straight to it. Spelling `$` as `%24` in the properties (in `Oracle::expand`, or in `expandStubXml`) makes MSBuild store the escaped form and decode it at the leaf or call. Only `$` needs respelling. Do not escape `%`: existing generators send `%20` and `%2520` as escaped-domain text on purpose. Escaping on the Rust side avoids any F# change. rejection_generative_diff.rs:2039 feeds values as the document writes them, so it wants the body evaluated: give it a separate raw method, or drop it if 1779 has already deleted that code. If the un-excluded values show path_split's must-commit reference failing because the walk declines a raw `$(` in a value, narrow the reference domain; that is a decline, not a wrong answer. The `eval` op's `stubXml` (Program.fs:294) has the same blind spot, and `judge_operands` excludes the same two dimensions for it; 1779 probably rewrites that sweep, so leave it out. Remove path_split's `%24(` workaround in the same change.
- tools/msbuild-condition-oracle/Program.fs:353: `sb.Append(escapeText propValue)` XML-escapes only, `$` goes through live
- crates/msbuild/tests/all/version_to_string_diff.rs:113: `map.insert(k.clone(), v.clone())`, the walk's side holds the text
- crates/msbuild/tests/all/version_to_string_diff.rs:39: `property table holds as text, so the two sides would grade different inputs (#1227)`
- crates/msbuild/tests/all/path_split_diff.rs:42 and :47: the same two exclusions
- crates/msbuild/tests/all/path_split_diff.rs:215: `entry.value.replace("$(", "%24(")`, a local workaround
- crates/msbuild/tests/all/rejection_generative_diff.rs:2039: `oracle.expand(expression, &props).is_some()`, the one caller found that passes values as a document writes them

## 4. The symlink lookup tests check the file, not only its directory

Issue: [1283](https://github.com/WoofWare/borzoi/issues/1283). Size S. Value: test gap.

**Claim.** Both symlink tests in global_json_lookup_diff accept a named global.json only when its canonical file and its canonical directory both equal those of the file hostfxr's trace names. A named path that does not exist, or that is some other entry in the right directory, fails.

**First test.** A new pure Rust test in crates/msbuild/tests/all/global_json_lookup_diff.rs of one shared comparison function that replaces both `governing` closures. With real/global.json and the directory real/app on disk, the function must refuse real/app against real/global.json, and real/missing.json against real/global.json, and must accept view/global.json against real/global.json where view links to real. Today's directory-only comparison accepts the first two. No reference tool is involved.

**Files.** `crates/msbuild/tests/all/global_json_lookup_diff.rs`, `crates/msbuild/src/sdk_resolver/global_json.rs`

**Suites.** borzoi-msbuild

**Note.** Keep the directory half: two links to one shared file from different directories must still differ, because sdk.paths resolves against the directory. The issue's second finding, a relative start, is an extra decline no caller reaches: document that start_dir must be rooted on `same_entry`'s caller rather than test it, since the test would need to move the process's working directory. The third, a scratch directory under someone's global.json, is out of scope there.

**What the first reader found on 1283.** Both findings are still in the code. The oracle's two symlink tests compare only the directory of the named file, so a lookup that named the wrong entry in the right directory would pass, which AGENTS.md calls a wrong harness. The relative start is only an extra decline that no caller reaches. Root cause: crates/msbuild/tests/all/global_json_lookup_diff.rs: the two local `governing` closures reduce each path to its canonical parent directory and drop the file. The `..` test also never checks that the file exists. Keep the directory half: two links to one shared file from different directories must still differ, because sdk.paths resolves against the directory. For the relative start, have same_entry read an empty parent as '.'. Its test needs a working directory that holds a global.json, and the working directory is process-wide, so run it in a child copy of the test binary, or instead document that start_dir must be rooted. The third finding in the issue, a scratch directory under someone's global.json, is declared out of scope there.
- crates/msbuild/tests/all/global_json_lookup_diff.rs: '(Some(ours), Some(theirs)) => governing(ours) == governing(theirs)', where governing is canonical(p.parent())
- crates/msbuild/tests/all/global_json_lookup_diff.rs a_dotdot_out_of_a_link...: 'ours.as_ref().map(governing) != theirs.as_ref().map(governing)', with no check that the file exists
- crates/msbuild/src/sdk_resolver/global_json.rs same_entry: canonicalises a.parent() and b.parent(), and an empty parent fails
- crates/lsp/src/sdk_discovery.rs for_project: 'if !project_path.has_root()' returns RelativeProjectPath

## 5. A test holds the guard on an Update that reads a stale value

Issue: [1148](https://github.com/WoofWare/borzoi/issues/1148). Size S. Value: test gap.

**Claim.** On main, update_may_strand treats an Update whose spec reads a value the walk is not certain of as one that may strand, even where the expansion reports no issue. A test over the stale channel fails when the operands_are_certain guard is removed.

**First test.** In crates/msbuild/src/with_imports_tests/hidden_content_readers.rs, with its parse and hidden_import helpers: <PropertyGroup><P>A.fs</P></PropertyGroup>, then the hidden import, then <ItemGroup><Compile Include="A.fs;B.fs" /><Compile Update="$(P)" CompileOrder="CompileLast" /></ItemGroup>. Assert a DiagnosticKind::UnmodelledUpdateBatch { update } with update == "$(P)". This should pass today and must be seen to fail with the operands_are_certain check removed: P holds one fragment, so the rest of the function answers false.

**Files.** `crates/msbuild/src/with_imports_tests/hidden_content_readers.rs`

**Suites.** borzoi-msbuild

**Note.** There is no red run on unmodified code, so the mutation check is the evidence: apply it, confirm it applied, restore from a copy. The list is uncertain anyway in the stale case (the walk is opaque), so the test pins the diagnostic, not the verdict. A second case moves the verdict but looks like an over-decline: a name whose first write was refused and which a clean literal then rewrites keeps its refused mark, so a one-fragment Update reading it declines although the value is exact. Do not pin that; mention it in your last message. Foundations 1779 and 1781 both keep update_may_strand and this guard.

**What the first reader found on 1148.** feed_update_batch is only in PR 1157, but update_may_strand is on main with the same operands_are_certain guard. Reading the code, a case the issue could not construct exists: a value bound before hidden content is stale, which fails is_certain, while had_issue looks only at undefined and unsupported reads. So the guard can be pinned by a pure Rust test. Root cause: No product defect. crates/msbuild/src/evaluator/item_pass.rs::update_may_strand has a guard no test distinguishes from the had_issue check after it, because existing cases use only undefined, unpinned or refused-and-unbound names, each of which also sets had_issue. Inferred by reading; I ran nothing. There is no red run on unmodified code, so the mutation check is the evidence: apply it, confirm it applied, restore from a copy. In the stale case the list is uncertain anyway (the walk is opaque, and expand_inner declines a stale read in compile context), so the test pins the diagnostic rather than the verdict. A second case moves the verdict but looks like an over-decline: a name whose first write was refused and which a clean literal then rewrites keeps its refused mark (RefusedOutcome::Keep), so a one-fragment Update reading it declines although the value is exact. Do not pin that as desired behaviour; mention it in the pull request. 1779 rewrites rejection.rs, where operands_are_certain lives, but this caller and the test should survive the move. The feed_update_batch half belongs to PR 1157 if that is restarted.
- crates/msbuild/src/evaluator/item_pass.rs:2721 if !rejection::operands_are_certain(state, &update) { return true; }
- crates/msbuild/src/evaluator.rs:1642 fn had_issue(&self) -> bool { self.had_undefined || self.had_unsupported }
- crates/msbuild/src/properties/trust.rs:331 is_certain requires unpinned, sdk_package, refused and stale all clean
- crates/msbuild/src/evaluator.rs:3438 unpinned_root_for_raw reads only .unpinned(), so expand_silent reports no issue for a stale value
- crates/msbuild/src/with_imports_tests/hidden_content_readers.rs:13 fn hidden_import() (existing helper that makes earlier values stale)

## 6. A test holds that a doubted import is no certain duplicate

Issue: [1046](https://github.com/WoofWare/borzoi/issues/1046). Size S. Value: test gap.

**Claim.** Where the walk follows an import whose `Project` reads a value hidden content may have rewritten, a later literal import of the same file is not skipped as a certain duplicate: a property written between the two, which that file also writes, reads as untrusted. A test over this shape fails if the followed import is registered as certain. Test only; the suspected bug is not live.

**First test.** In crates/msbuild/src/with_imports_tests/hidden_content_readers.rs, with its parse and hidden_import helpers. a.props is <Project><PropertyGroup><X>from-a</X></PropertyGroup></Project>. The body is <PropertyGroup><Side>a.props</Side></PropertyGroup>, the hidden import, <Import Project="$(Side)" />, <PropertyGroup><X>between</X></PropertyGroup>, then <Import Project="a.props" />. Assert that property("X") is Untrusted. This passes today by reading the code; it was not run. MSBuild may give `from-a`: it does when the hidden file rewrites Side (checked against the oracle in the issue's comment). Show the test can fail by making `register_import` in evaluator/directory_build.rs record a doubted import in `imports_seen`, which should leave X as `Value("between")`.

**Files.** `crates/msbuild/src/with_imports_tests/hidden_content_readers.rs`

**Suites.** borzoi-msbuild

**Note.** This ticket was first judged closable and a second reader disagreed, so its claim and test were written from the issue and the code. If the test fails on unmodified code, the bug is live after all: park it and report it, because the fix would be in walk_import_file, which foundation 1779 rewrites. The issue asked for the shape in fsproj_stale_gate_diff; its side_path_a.props writes nothing and is never imported literally later, so adding it there needs both and .NET. The unit pin is enough to close the issue.

**What the first reader found on 1046.** The suspected route needs an import followed on a stale path to land in imports_seen. A value goes stale only when the walk latches opaque, and walk_import_file sends every import made while opaque through within_followed_import, which registers it as doubted. A later literal import of that file then reaches doubted_duplicate, which makes the whole evaluation uncertain instead of skipping it. The leftover case in the comment (fallback already set) also registers as doubted, because every place that sets fallback pushes doubted_walk too. Fixed by reading the code; I ran nothing. No test on main pins this exact shape: the comment's `a_value_written_before_a_possible_first_import_is_not_named` is in fsproj_candidates_diff, which exists only in the unmerged PR 1051. The nearest pins on main are in with_imports_tests/hidden_content_readers.rs (`an_import_made_inside_a_followed_undecided_import_is_not_a_certain_duplicate`, `an_import_after_hidden_content_may_be_a_duplicate_of_a_hidden_one`). Before closing, a cheap pure-Rust pin there would settle it: Side=a.props, a hidden import, `<Import Project="$(Side)"/>`, X=between, then a literal import of a.props that writes X; X must be Untrusted. The generator in fsproj_stale_gate_diff has no later literal import of side_path_a.props, and that file writes nothing there.
- crates/msbuild/src/evaluator.rs:7369 `if state.directory_build.fallback.is_none() && let Some(hidden) = state.walk_opaque.clone()` then within_followed_import (from 35c2c29fd, #934)
- crates/msbuild/src/evaluator/directory_build.rs:286 register_import: `match self.doubted_walk.last()` Some goes to doubted_imports, None to imports_seen
- crates/msbuild/src/evaluator/directory_build.rs:350 `if bookkeeping.involves_followed_import(walk)` then `everything_uncertain(...)`
- crates/msbuild/src/evaluator.rs:3208 latch_walk_opaque calls `self.lookup.go_stale(...)` and sets walk_opaque; stale_gate_cause's neighbour asserts "a stale gate exists only after a latch"
- crates/msbuild/src/evaluator.rs:6283 `if let Some(cause) = path_stale { state.latch_walk_opaque(...)` marks everything bound before the import stale again
- issues/1046.md comment: the shape was checked against the MSBuild oracle and "does not reproduce the defect"

## 7. Our reserved names are held to SDK 11's MSBuild too

Issue: [980](https://github.com/WoofWare/borzoi/issues/980). Size S. Value: test gap.

**Claim.** `every_installed_msbuild_reserves_our_names` holds `MSBUILD_RESERVED_NAMES` to the reserved set of every SDK under BORZOI_DOTNET_ROOT_SDK11, SDK 11's prerelease included, in both directions. No other differential changes its SDK set.

**First test.** In `reserved_global_diff::every_installed_msbuild_reserves_our_names`, list the SDKs of BORZOI_DOTNET_ROOT_SDK11 (as `toolset_visual_studio_version_diff` does) and assert that the list holds one of major 11. Today the SDK 11 child should fail to load its MSBuild, because `spawn_for_sdk` sets no roll-forward. Once the child gets DOTNET_ROOT=<that root>, DOTNET_ROLL_FORWARD=LatestMajor and DOTNET_ROLL_FORWARD_TO_PRERELEASE=1 for a major above 10, its `reservedNames` answer is compared with our list. The issue reports that dotnet/msbuild main has the same 25 names, so the comparison is expected to pass once the child starts.

**Files.** `crates/msbuild/tests/all/reserved_global_diff.rs`, `crates/msbuild/tests/all/common/mod.rs`

**Suites.** borzoi-msbuild

**Note.** crates/lsp/examples/eval_counts.rs already runs this oracle on SDK 11 with these variables. Set them after `scrub_oracle_env`, and only for SDKs of major above 10. The `reservedNames` op reflects over `Microsoft.Build.Internal.ReservedPropertyNames`, so confirm that the class still has that shape in SDK 11 (its `kinds` count guards this). Correct the comment at reserved_global_diff.rs:205. Leave the one in common/compile_order.rs alone: that differential still doesn't run on SDK 11, and foundation 1779 rewrites the file. Without .NET, skip this ticket.

**What the first reader found on 980.** Item 2 is done: `project`, `items` and `itemsMeta` evaluate through a `ProjectInstance`. Item 1 is still open: `reserved_global_diff::installed_sdks` lists only the default dotnet root, so nothing compares SDK 11's reserved names with ours. The stated obstacle (a net10 oracle can't load SDK 11's MSBuild) already has a workaround in `eval_counts`, which runs the same oracle on SDK 11 by rolling forward. Root cause: crates/msbuild/tests/all/reserved_global_diff.rs::installed_sdks reads only `dotnet_root_from_env()`. crates/msbuild/tests/all/common/mod.rs::Oracle::spawn_for_sdk starts the net10 apphost with no DOTNET_ROOT for the pinned SDK's own root and no roll-forward, so it cannot host an SDK 11 MSBuild. Set the variables after `scrub_oracle_env`, and only for SDKs of major above 10. The `reservedNames` op reflects over `Microsoft.Build.Internal.ReservedPropertyNames`, so confirm that the class still has that shape in SDK 11 (its `kinds` count guards this). Then update the comments that say the oracle cannot load SDK 11 where they stop being true: reserved_global_diff.rs:205, common/compile_order.rs:492 and flake.nix:228 and 242. Don't widen the compile-order differential here. Closing item 1 closes the issue.
- crates/msbuild/tests/all/reserved_global_diff.rs:205 "The corpus root's SDK 11 is not among them: its MSBuild needs the .NET 11"
- tools/msbuild-condition-oracle/Program.fs:188 "`project`, `items` and `itemsMeta` evaluate as a build does, through a `ProjectInstance`"
- crates/lsp/examples/eval_counts.rs:351 "cmd.env("DOTNET_ROLL_FORWARD", "LatestMajor")" for major > 10, on this same oracle
- crates/oracle-harness/src/workload_oracle.rs:141 "if major > 10" sets the same two variables

## 8. An unreadable target file is a finding, not a panic

Issue: [1027](https://github.com/WoofWare/borzoi/issues/1027). Size S. Value: test gap.

**Claim.** For an exact TargetRead whose definition names a file that cannot be read, check_target returns Err naming that file, the read error and MSBuild's answer. It never panics on our side's file. Every readable file gets the same result as today.

**First test.** A new pure #[test] in crates/msbuild/tests/all/common/mod.rs, or in a small group declared in main.rs. Build TargetRead { exact: true, definition: Some(TargetDefinition { file: <tempdir>/missing.targets, range: 0..1, xml: String::new() }) } and theirs = json!({"file": <an existing file>, "line": 1, "column": 1}). Expect Err mentioning missing.targets. Today it panics with 'read ...missing.targets'. No reference tool is involved.

**Files.** `crates/msbuild/tests/all/common/mod.rs`

**Suites.** borzoi-msbuild

**Note.** Low value: the panic is loud, so nothing passes wrongly today; what is lost is the rest of the import-graph sweep and its count. The other two callers panic on Err themselves, with the case's context, and need no change. Leave the expect on theirs["file"] alone: that is the oracle's protocol, not a finding about us.

**What the first reader found on 1027.** check_target returns Result<bool, String>, so its callers can record a mismatch, but it still panics if the file our walk names cannot be read. One caller (the SDK import-graph sweep) turns Err into a counted Finding, so there the panic loses the case and the census. The fix is a few lines. Root cause: crates/msbuild/tests/all/common/mod.rs::check_target: the (Some(ours), false) arm reads ours.file with read_to_string(..).unwrap_or_else(panic!) although the function already has an Err channel for a disagreement. Low value. The panic is loud, so no wrong pass is possible today; what is lost is the rest of the sweep and the count. The other two callers (fsproj_target_definitions_generative_diff.rs:150 and restore_cone_census.rs:1025) panic on Err themselves, with the case's context, so they need no change. A file the walk read can only be missing here if the walk names a wrong path or the tree has been removed, so I found no generated case that reaches it. Leave the expect on theirs["file"] alone: that is the oracle's protocol, not a finding about us.
- crates/msbuild/tests/all/common/mod.rs:2025 pub fn check_target( ... ) -> Result<bool, String>
- crates/msbuild/tests/all/common/mod.rs (check_target, Some/false arm): .unwrap_or_else(|e| panic!("read {}: {e}", ours.file.display()))
- crates/msbuild/tests/all/fsproj_sdk_import_graph_generative_diff.rs:2005 Err(why) => outcome.findings.push(Finding {
- crates/msbuild/src/evaluator/reads.rs:58 pub struct TargetRead (public fields, so a unit test can build one)
