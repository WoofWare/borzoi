# Fix what the review found in `msbuild-build-folder`

Stack `fix-msbuild-build-folder`. Branch: `claude/night/fix-msbuild-build-folder`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-build-folder.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-build-folder` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-build-folder
    git switch -c claude/night/fix-msbuild-build-folder FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-build-folder`, so the coordinator knows you have finished.

## 1. Two oracle methods bypass Oracle::request, so their whole-project evaluations still run in crates/msbuild

R3: a test checks less than it claims. In `09c669345`, at `crates/msbuild/tests/all/common/mod.rs:934 (design_time_rejection) and :899 (design_time_verdict)`.

**What goes wrong.** On an `Oracle::spawn()` child, take a document at `with/Demo.fsproj`, with an `obj/` folder beside it: `<P>obj\</P>` followed by `<PropertyGroup Condition="'$(P)' == 'obj/' And 1 &lt; abc"/>`. `project_design_time` goes through `Oracle::request`, is marked, runs in `with/`, reads `obj/`, reaches the ill-typed comparison and answers `None` (rejected). `design_time_rejection_code` on the same document and path sends no `startInProjectFolder`, so it runs in the child's own start (crates/msbuild, no `obj`), reads `obj\`, short-circuits and answers `Ok(None)` (MSBuild evaluates it). The commit's closed set is every op whose request carries `path` or `project`, sent through `spawn`, `spawn_with_sdks_path`, `spawn_for_sdk_with_sdks_path` or `spawn_with_locale`. The doc on `Oracle` says the same. Both should have moved. `msbuild_rejects` in common/compile_order.rs grades the walk's rejection certainty through this path on a `spawn_for_sdk_with_sdks_path` child, and using_task_registration_diff uses it on `Oracle::spawn()`. I found no current fixture whose rejection turns on a relative folder, so nothing is graded wrongly today.

**Evidence.** `Oracle::request` inserts the mark: `if self.start_in_project_folder { ... fields.insert("startInProjectFolder", true) }`. `design_time_verdict` builds `{"op":"project","xml":..,"path":..,"designTime":true}` and `design_time_rejection` builds `{"op":"rejectionCode","xml":..,"path":..}`, and each then calls `self.child.request(&line)` directly (lines 899 and 934, already so at 09c669345). In Program.fs, `projectFolder` returns `None` unless `startInProjectFolder` is true, so `inFolder` does not move. The new test covers only `project`, `evaluated` and `expand`.

**Suggested fix.** Put the marking and serialising in one private `send(&mut self, req) -> serde_json::Value` that returns the raw response. Have `request` (which panics on `error`) and these two methods all call it. Otherwise, narrow the doc on `Oracle` and the commit's closed set to exclude `design_time_verdict` and `design_time_rejection[_code]`.

**Second reader.** Confirmed by reading; still true at the head. `Oracle::request` is the only place that inserts `startInProjectFolder`. `design_time_verdict` (op `project`) and `design_time_rejection` (op `rejectionCode`) serialise their own request, each carrying `path`, and call `self.child.request(&line)` directly. In Program.fs, `projectFolder` returns None without the mark, so `inFolder` runs them where the child started. `respondRejectionCode` builds the whole `Project` there and does not change directory itself. Both ops fall in the commit's closed set (requests carrying `path`, sent through `spawn` and the other constructors with no working directory) and under the new doc on `Oracle`. The commit's list of exceptions doesn't name them. So for `<P>obj\</P>` with `obj/` beside the project, `project_design_time` and `design_time_rejection_code` on the same child evaluate from different folders. Callers include `msbuild_rejects` in common/compile_order.rs and using_task_registration_diff.rs. The reporter found no current fixture that is graded wrongly, and I did not check that independently, so this is a gap in the harness's stated claim, not a live wrong grade.

## 2. The <Choose> differential says the pure walk declines, but nothing asserts it

R3: a test checks less than it claims. In `a15d73f0a`, at `crates/msbuild/tests/all/path_fixup_expansion_diff.rs:1509`.

**What goes wrong.** The test is `a_when_after_an_undecided_one_on_a_relative_backslash_declines`. Suppose `parse_fsproj` alone went back to deciding the second `<When>` with the folder taken as missing. It would then publish `R=before` and the default target name as certain. The `pu` mode is held to MSBuild started in `cwd-empty`, where the answer is also `before`, so `check` sees no violation. `seen.served` and `seen.supplied` do not look at the pure walk either. The test passes, although its doc says the walk 'declines `R` and the name, served, supplied and pure alike' and the commit message says 'a decline in every mode (served, supplied, pure)'.

**Evidence.** In `grade`, `served = true` is set only when `mode == counted`, and `counted` is "served with imports" for every read but identities. A "served pure" claim only ever adds a violation (when it is wrong at `served_start` = `cwd-empty`) or a `seed_guesses` entry (only when the document holds no `\`, and this one does). The test asserts `seen.moved`, `!seen.served` and `seen.supplied == 0`, and nothing about `pu`. The three new unit tests in startup_directory.rs use the walk with imports.

**Suggested fix.** Drop 'and pure' from the test's doc and 'pure' from the message, or add one assertion that `claim(&parse_fsproj(..), None, read)` is `None` for this document.

**Second reader.** Confirmed. In `grade`, `served` is set only for the mode `counted`, which is "served with imports" for `Property` and `TargetName` reads, and `supplied` counts only the startup-supplied evaluations. A `pu` claim is compared only with MSBuild started in `cwd-empty`, where `obj\$(N)` stays `obj\obj`, the second `<When>` is false, and `R` is `before`. A pure walk that committed `before` would therefore match and raise no violation. `seed_guesses` needs a document with no `\`, and this one has one. The test asserts only `moved`, `!served` and `supplied == 0`, while its doc says the walk declines "served, supplied and pure alike". The behaviour itself looks right today, because `handle_choose` and `decide_without` are shared by both walks. Only the assertion for the pure walk is missing. Severity is low: one more assertion, or dropping "and pure" from the doc, settles it.

## 3. The SDK obj\ and bin\ test now passes if the walk commits nothing

R3: a test checks less than it claims. In `42f89d0f8`, at `crates/msbuild/tests/all/path_fixup_expansion_diff.rs:2353`.

**What goes wrong.** Remove the `observer.started_in(start)` call in `parse_fsproj_observed` (lib.rs:1929). Every relative probe then returns `Adjusted::Unasked`, so BaseIntermediateOutputPath, BaseOutputPath, and the AssemblyName gated on them all become untrusted. `claim()` returns None for each name, the `if let Some(ours)` body never runs, `wrong` stays empty, and `sdk_output_paths_moved_by_the_startup_directory_are_pinned` passes. The same happens for any later change that makes the SDK's own `obj\` decline. The test should fail there: its doc says the walk asks where each build starts and makes 'the trusted `obj/`' claim. Other new tests catch the removed call on hand-written projects, but none asserts that the real SDK chain's `obj\` is committed.

**Evidence.** Lines 2336-2347 push to `wrong` only inside `if let Some(ours) = claim(parsed, None, Read::Property(name)) && ours != ...`. Lines 2353-2357 then assert `wrong == []`. The remaining assertions (`spellings`, `names`) read only MSBuild's `answers`. Before this commit the assertion was `wrong == SDK_WRONG_CLAIMS`, a non-empty list, so it also proved the walk committed those names. The doc at 2247-2248 says 'MSBuild contradicts no claim, the trusted `obj/` among them'. In the other tests under crates/*/tests/all, the only `BaseIntermediateOutputPath` value I found is a global `obj/` set in common/sdk_chain.rs:35.

**Suggested fix.** Also assert what the walk commits: that `served` reads BaseIntermediateOutputPath as `obj/` and AssemblyName as `Moved`, and that the walk supplied with `elsewhere` reads `obj\` and `App`. The test's name could drop 'are_pinned', since nothing is pinned any more.

**Second reader.** Confirmed by reading. `wrong` is only pushed inside `if let Some(ours) = claim(..)`, and `claim` returns None for Untrusted and UnsetInexact reads. The later assertions (`spellings`, `names`) read only MSBuild's `answers`. With `started_in` gone, `Observer::start` is None, so `path_fixup::adjust` returns `Unasked`. That raises PathAdjustmentUndecided, nothing is claimed for the `obj\` family, and `wrong == []` still passes. The parent commit's non-empty SDK_WRONG_CLAIMS list did prove that the walk committed those names, so this commit removed that check. I looked for another test that asserts the real SDK chain's own `obj\` is committed and found none. sdk_chain.rs passes `obj/` as a global. fsproj_assembly_name_perturbation_diff uses the condition only on cases with no must-commit. fsproj_global_perturbation_diff covers only BaseOutputPath, set to forward-slash values. Hand-written startup_directory tests do catch the specific mutation, as the report says, but this test's doc claims the trusted `obj/` and does not check it. Running the test with `started_in` removed would confirm it.

## 4. The changed import-rejection test cannot tell which file was opened, and its new comment names the wrong one

R3: a test checks less than it claims. In `42f89d0f8`, at `crates/msbuild/src/with_imports_tests/rejection.rs:1319`.

**What goes wrong.** The project is in `proj/`, which holds `sub/`, with `P=sub\x/../refused.props` and `<Import Project="$(P)"/>`. Started in `proj/`, MSBuild finds `sub`, rewrites the value to `sub/x/../refused.props`, and opens `proj/sub/refused.props`. The new comment says it opens `proj/refused.props`, which is the answer when `sub` is missing. The test writes the same refused text to both files, so a walk that asked the probe wrongly and followed `proj/refused.props` would still give a certain rejection and pass.

**Evidence.** Lines 1319-1321: 'whose `..` pops `sub\x` whole or `x` alone as MSBuild's working directory holds `sub` or not ... A build started in the project's folder, which holds `sub`, opens `proj/refused.props`.' Lines 1326-1329 write `refused` to both `proj/refused.props` and `proj/sub/refused.props`. The sibling test's comment at about line 1217 has it the right way round: `sub\x/../there.props` opens `sub/there.props` where `sub/` is a directory, and `there.props` where it is not.

**Suggested fix.** Make `proj/refused.props` a harmless `<Project />`, so only opening `proj/sub/refused.props` rejects. Correct the comment to say MSBuild pops `x` alone and opens `proj/sub/refused.props`.

**Second reader.** The comment is wrong. The project's folder holds `sub`, so `sub\x/../refused.props` is rewritten to `sub/x/../refused.props`. That pops `x` alone and opens `proj/sub/refused.props`, not `proj/refused.props`. The sibling test's comment (about line 1217) has it the right way round. Both files hold the same refused text, so the test passes whichever is opened, which is how the false comment went unnoticed. One part of the scenario is overstated. If the probe were wrongly answered 'missing', `adjustment_settles` would return false and the import would be declined. That is a Possible rejection, and `assert_rejected` requires Certain, so a wrong probe alone does fail this test. What the test cannot see is which file was opened. The main repair is the comment; making `proj/refused.props` harmless closes the rest.

## 5. The plan document still states the contract this commit removed from sdk_import_project_path_diff

R4: tidiness. In `53d70b82f`, at `docs/msbuild-unix-path-fixup-plan.md:109`.

**What goes wrong.** A reader of the 'Plain imports' entry is told that `sdk_import_project_path_diff` 'runs MSBuild from three working directories and holds every commit to all of them'. Since 53d70b82f that is false. A served commit is held only to MSBuild run in the project's own folder, and each supplied evaluation only to its own start. For a plain import whose property supplies `sub\S.props`, where MSBuild's answer moves with the directory, the old harness required a decline and the new one accepts the project folder's answer.

**Evidence.** Lines 108-110 at the head read: 'The pieces' decisions are not modelled; `sdk_import_project_path_diff` runs MSBuild from three working directories and holds every commit to all of them.' The commit deleted `msbuild_seen_from_every_cwd`, which turned a moving answer into an `Err` the walk had to decline. It added `check_every_start_supplied`, which compares each supplied start with MSBuild started there, and it now passes `theirs` (run from `proj.parent()`) to the served assertion. The commit touches no file under docs/, and the sentence is unchanged at the head of the branch.

**Suggested fix.** Replace the clause with: 'holds the served walk to MSBuild started in the project's folder, and the walk given each of three starts to MSBuild started there'.

**Second reader.** Confirmed. Lines 109-110 of docs/msbuild-unix-path-fixup-plan.md at the head still say `sdk_import_project_path_diff` "runs MSBuild from three working directories and holds every commit to all of them". 53d70b82f deleted `msbuild_seen_from_every_cwd`, which turned an answer that moves into an `Err` the walk had to decline. The served walk is now held only to `theirs`, run from the project's folder, and `check_every_start_supplied` holds each supplied evaluation to MSBuild started in that one directory. No commit is held to all three. The later commits edited other parts of this document (the Expansions entry and the provenance section) but not this sentence. Documentation only.

## 6. The message says nothing changes for condition_trust with no directory, but an SDK-tainted name beside a relative `\` does change

R4: tidiness. In `a15d73f0a`, at `crates/msbuild/src/evaluator/item_pass.rs:4099`.

**What goes wrong.** Take `<Foo Include="x" Condition="'$(T)' == 'x' And '$(P)' == 'obj/'"/>`, where `T` is SDK-package-tainted and `<P>obj\</P>` is project text. Before this commit, `condition_trust(cond, None)` got `Decided(false)` from the second conjunct and returned `Trust::of_exact_decision()`, so `sdk_package()` was `None` and the item was a clean skip. Now the second conjunct is undecided with no file system, so `decide_without` returns `Unsupported`. `condition_trust` falls back to `trust_for_raw(cond)`, `sdk_package()` is `Some`, and `walk_generic_item_child` taints the `Foo` list. The new result is only an extra decline, so it is sound. The message's 'its one such caller reads only the SDK-package taint, so nothing changes there' is still not true.

**Evidence.** evaluator.rs:3539 `condition_trust` returns `Trust::of_exact_decision()` when `condition_is_decided_exactly`, else `self.trust_for_raw(cond)`. `condition_is_decided_exactly` counts a name as unknown when `reference_is_untrusted()`, which is `unpinned.is_some() || sdk_package.is_some()` (trust.rs:485). An SDK-tainted name is therefore exactly what sends this caller into `decide_without` with no probes. item_pass.rs:4090-4103 returns `condition_tainted || sdk_tainted`.

**Suggested fix.** Reword that sentence of the message: there, a condition reading an SDK-tainted name that only a relative `\` settled now keeps the taint, which only declines more. No code change is needed.

**Second reader.** Confirmed by tracing a15d73f0a. An SDK-package-tainted `T` makes `reference_is_untrusted()` true, so `condition_is_decided_exactly(cond, None)` goes on to `decide_without` with no probes (when `walk_opaque` is unset, which SDK taint alone does not set). In `judge_chain` the `T` operand gives an unknown value. Before the commit, `'$(P)' == 'obj/'` then came out false and absorbed the `And`, giving `Decided(false)`, `of_exact_decision()` and no SDK taint. Now `substitute_declining_relative_probes` reports `PathAdjustmentUndecided`, the operand is unevaluated, and the result is `Unsupported`. `condition_trust` then falls back to `trust_for_raw`, whose `sdk_package()` is Some. The first check, `evaluate_item_condition_silent`, has probes and still decides false, so the taint comes only from this call, and `walk_generic_item_child` now taints the `Foo` list where it used to skip cleanly. The message's "so nothing changes there" is therefore false. The behaviour is only an extra, sound decline inside the commit's stated claim, so the defect is just the sentence in the commit message, not the code.

## 7. The message says the corpus manifest did not move, but the test that checks it was not in the listed runs

R4: tidiness. In `42f89d0f8`, at `crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs:91`.

**What goes wrong.** The message ends: 'fsproj_msbuild_corpus_diff.txt and restore_cone_reads_fixtures.txt did not move in these runs.' The runs it lists are plain `cargo test -p borzoi-msbuild` ('50 ignored'), `cargo test -p borzoi`, fmt, clippy and doc. The only test that reads fsproj_msbuild_corpus_diff.txt is `#[ignore]`d, so those runs could not have shown movement. The manifest is also missing from the message's 'Not regenerated, and may move' list. Whoever lands this would believe the real-project MSBuild sweep had been checked against a change to how every relative `\` is evaluated.

**Evidence.** fsproj_msbuild_corpus_diff.rs:90-92 is `#[test] #[ignore = "real-corpus MSBuild oracle; run explicitly under nix develop"] fn fsproj_msbuild_corpus_diff()`. tools/ci/corpus-sweeps.sh:110-111 runs it through `ignored_filters`. The ticket's done-when requires `corpus-sweeps.sh msbuild` to have run, or the commit to say it did not. The previous commit, a15d73f0a, does say 'Ignored sweeps and the corpus gate were not run'; this one does not. The claim does hold for restore_cone_reads_fixtures.txt, because `restore_cone_census::fixtures` is not ignored.

**Suggested fix.** Run `bash tools/ci/corpus-sweeps.sh msbuild` before landing. Otherwise move fsproj_msbuild_corpus_diff.txt (and fsproj_msbuild_corpus_second_walk.txt, which the same test writes) to the 'not regenerated, and may move' list.

**Second reader.** Confirmed. The only function that reads fsproj_msbuild_corpus_diff.txt (and fsproj_msbuild_corpus_second_walk.txt) is `fsproj_msbuild_corpus_diff`, through `check_manifest`, and it is `#[ignore]`d. The file's non-ignored tests are helper unit tests that never open the manifest. The message lists only plain `cargo test` runs with '50 ignored', so 'did not move in these runs' says nothing about that manifest. The ticket required `corpus-sweeps.sh msbuild` to have run, or the commit to say it did not. The message does neither, and it leaves this manifest out of its 'Not regenerated, and may move' list. The statement is only valid for restore_cone_reads_fixtures.txt.

## 8. Several code comments and one AGENTS.md sentence contradict the new rule

R4: tidiness. In `42f89d0f8`, at `crates/msbuild/src/properties/path_fixup.rs:9`.

**What goes wrong.** A reader of the module that now asks relative probes in the project's folder is told in its header that no served evaluation can know that folder. The same old rule remains in four other places, and the new AGENTS.md sentence says more than the code does. For example, `parse_fsproj` on `<N>obj</N><R Condition="'obj\$(N)' == 'obj/obj'">x</R>` decides that condition false with no file system, while AGENTS.md says such a condition declines.

**Evidence.** (1) path_fixup.rs:9-10: a relative segment 'is probed under the MSBuild process's working directory, which no evaluation the LSP serves knows'. (2) properties/mod.rs:689-690, on `substitute_with_fs`, says only 'probes of absolute paths' are asked through the observer, and `Adjust::Pieces` at 759-761 says the same. (3) src/tests.rs:10855-10860 says the property-table differential 'does not yet exist' and 'building it is part of milestone 1', a milestone this commit deletes from the plan. (4) with_imports_tests/project_reference_remove.rs:196-199 says which path `->Exists()` probes 'is not the project's to say'. The ticket listed that file, but the commit does not touch it. (5) crates/msbuild/AGENTS.md:189-190 says 'a condition decided with no file system declines such a probe'. In the pure walk, evaluator.rs:5306 calls `condition::evaluate_at(cond, &state.lookup, None, ...)`, which sets `Relative::MissForProjectText` (condition.rs:332-347), so ordinary conditions there take the probe to miss.

**Suggested fix.** Correct the comments in (1), (2) and (4), and delete the NB paragraph in (3). In AGENTS.md, limit the last clause to conditions decided through `decide_without` and `decided_conjunctwise`, such as a `<When>` after an undecided one.

**Second reader.** All five places check out at the head. (1) The path_fixup.rs header still says a relative segment is probed under a directory 'which no evaluation the LSP serves knows', while `adjust` in the same file now asks it in `Observer::start`. (2) The docs on `substitute_with_fs` and `Adjust::Pieces` mention only probes of absolute paths being asked through the observer. (3) The tests.rs NB says the differential from two working directories does not exist and belongs to milestone 1, which this commit deletes from the plan. (4) The project_reference_remove.rs comment still says the probed path 'is not the project's to say'; the ticket listed that file and the commit does not touch it. (5) The AGENTS.md sentence is too broad. In `parse_fsproj`, ordinary conditions go through `evaluate_at(.., None, ..)`, which sets `Relative::MissForProjectText`. So `'obj\$(N)' == 'obj/obj'` with N from the body is decided false rather than declined. Only `decide_without` and `decided_conjunctwise` use `Relative::Undecided`. These are documentation errors only.

## 9. The plan document keeps the old answer in its reference sections and points at text this commit deleted

R4: tidiness. In `42f89d0f8`, at `docs/msbuild-unix-path-fixup-plan.md:35`.

**What goes wrong.** The document's status note says a relative probe is asked in the folder the build is taken to start in. Its reference table still says property values are not decidable by us, because 'We have no MSBuild process and therefore no cwd to consult'. Two cross-references now lead nowhere.

**Evidence.** Lines 35 and 40 give '**No**' and 'no cwd to consult'. Lines 106-110 say `unix_adjustment_rewrites` asks `path_fixup::unix_path_probe`, commits only for `.`/`..` or an absolute segment, 'and declines the import otherwise'; it now calls `path_fixup::adjust` and asks relative segments too. Line 110 says sdk_import_project_path_diff 'holds every commit to all of them', but that test now holds each walk to one start. Line 166, in a paragraph this commit edited, says 'see the three defects below', and line 181 says 'the counter-example above'. The parent version had both, at its lines 192 ('Three facts the design must respect') and 211 ('Oracle-pinned counter-example'), and this commit removed them.

**Suggested fix.** Change the table row and the sentence after it to say the build is taken to start in the project's folder. Update the 'Plain imports' entry, and delete the two dangling references.

**Second reader.** Confirmed in the document at the head. Line 35 still answers '**No**' for property values, and lines 40-41 say there is 'no cwd to consult' and the value is 'genuinely ambiguous'. That contradicts the status note at lines 12-14 and the Expansions entry. The Plain imports entry (lines 106-110) says `unix_adjustment_rewrites` asks only `.`/`..` and absolute segments and declines otherwise, but it now calls `path_fixup::adjust`, which also asks relative segments. It also says sdk_import_project_path_diff holds every commit to all three directories. That test now holds the served walk to the project's folder and each supplied walk to its own start. 'See the three defects below' (line 166) and 'the counter-example above' (line 181) both point at text this commit removed. The example itself survives inline at line 182, so that second loss is small.

