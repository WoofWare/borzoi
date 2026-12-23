# Fix what the review found in `msbuild-sdk-pick`

Stack `fix-msbuild-sdk-pick`. Branch: `claude/night/fix-msbuild-sdk-pick`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-sdk-pick.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-sdk-pick-5g1cu0` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-sdk-pick-5g1cu0
    git switch -c claude/night/fix-msbuild-sdk-pick FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-sdk-pick`, so the coordinator knows you have finished.

## 1. The workload-set differential now panics: it unwraps parse_global_json on form-feed documents that this commit refuses

R1: wrong on realistic code. In `1b8aec522`, at `crates/msbuild/tests/all/workload_locator_diff.rs:1882`.

**What goes wrong.** Run the ordinary (not ignored) test workload_sets_and_the_install_state_are_applied_as_the_resolver_applies_them, seed 0x0818_5e75, 300 cases. One arm in twelve of the generated global.json bodies is `{\u{c}"sdk": {...}}`. parse_global_json now returns Err(Syntax) for any form feed, and sweep_sets calls `.expect("the generated global.json parses")` on it. I replayed the generator's SplitMix64 draws in a short script: 10 of the 300 cases (first at case 22) take that arm. So the test panics on its fixed seed for the first SDK graded. The ignored soak twin (2000 cases) uses the same code. Before the commit the host-side parse skipped the form feed, gave `workloads: Unmodelled`, and the sweep checked that we decline. The test should pass. As it stands, the borzoi-msbuild suite is red once this commit lands.

**Evidence.** workload_locator_diff.rs:1832-1837: `// A form feed, which the host-side parse skips and the workload reader throws on.  1 => { in_domain = false; format!("{{\u{c}\"{sdk}\": {{{}}}}}", ...) }`. Lines 1881-1885: `borzoi_msbuild::parse_global_json(&host_fs::read_to_string(path).unwrap()).expect("the generated global.json parses").workloads`. global_json.rs:270: `if let Some(position) = text.find(['\u{c}', '\0']) { return Err(GlobalJsonError::Syntax {..}) }`. `git diff d7dcdcd26~1 HEAD` does not touch workload_locator_diff.rs, so no later commit on the branch repairs it. The commit message says it ran the suite of borzoi-msbuild "(results below)", but no results follow, so the failure isn't disclosed.

**Suggested fix.** Delete the form-feed arm (`1 =>`) from gen_set_layout. The shape can no longer reach the workload reader, because parse_global_json refuses the document first. The arm makes no RNG draws of its own, so the rest of the seeded sweep is unchanged. Then run workload_locator_diff:: before landing.

**Second reader.** Confirmed by reading and by replaying the generator; I did not run the test. gen_set_layout's arm `1 =>` writes a global.json with a raw form feed. sweep_sets then calls `.expect("the generated global.json parses")` on parse_global_json, which returns Err(Syntax) for any form feed (global_json.rs:270), before comments are stripped. No guard sits between the two. My own SplitMix64 replay of seed 0x08185e75 over 300 cases takes that arm 10 times: cases 22, 42, 100, 111, 202, 208, 213, 245, 259 and 278. The test is not ignored, its module is declared in main.rs, and graded_sdks asserts that it has SDKs to grade. So it panics at case 22 of the first SDK in the devshell and in CI. No later commit on the branch touches workload_locator_diff.rs. The commit message says the suite was run with '(results below)' but gives no results. The product's own answer is a sound decline; the defect is that a required suite goes red. The proposed fix is safe, because the arm draws nothing from the RNG beyond the shared `below(12)`.

## 2. The refusal text still leaves out one rule: the three numbers must be ASCII digits

R2: wrong on contrived input. In `ccab0d0ad`, at `crates/msbuild/src/sdk_resolver/global_json.rs:215`.

**What goes wrong.** `{"sdk":{"version":"11.0.１００"}}`, with the patch in fullwidth digits, a spelling the repo's own `version_spelling::spellings` draws. `modelled_version_number` refuses it because the bytes are not ASCII digits. The message says only that each number has no sign or leading zero and is at most 2147483647, with a patch of at least 100. The pin reads as meeting all of that, so the user again cannot tell why it was refused. The commit's title and claim say the text states every rule. The variant's doc comment does state this one; the displayed text does not.

**Evidence.** global_json.rs:214-218: "major.minor.patch[-prerelease], each number without a sign or leading zero and at most 2147483647, with a patch of at least 100; a prerelease is dot-separated non-empty identifiers of lower case ASCII letters, digits and hyphens, ...", where ASCII is said only of the prerelease. Doc comment at 156-158: "each number ASCII digits with no sign and no leading zero". The rule itself, in sdk_resolver.rs `modelled_version_number`: `!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())`.

**Suggested fix.** Change the text to "each number ASCII digits without a sign or leading zero", matching the doc comment. Or narrow the commit's claim to the prerelease rules it adds.

**Second reader.** For `11.0.１００`, `parse_sdk_block` splits three parts and `modelled_version_number` refuses the last, because its bytes are not ASCII digits. The result is `UnmodelledVersion`. The displayed text requires each number only to have no sign or leading zero, to be at most 2147483647, and the patch to be at least 100. It says ASCII only of the prerelease's letters. The fullwidth pin reads as meeting all of that, and no other clause of the text covers it. The variant's doc comment does say 'each number ASCII digits', so the author knew the rule and left it out of the text. The commit claims the text 'states every rule parse_sdk_block applies to sdk.version', so the claim is false for this input. The input is contrived, though the repo's own `version_spelling::spellings` draws it. The pin is still correctly refused, so only the explanation is incomplete.

## 3. a_document_the_workload_reader_throws_on_is_unmodelled no longer asserts anything

R3: a test checks less than it claims. In `1b8aec522`, at `crates/msbuild/src/sdk_resolver/global_json/tests.rs:1437`.

**What goes wrong.** Both documents in the loop contain a raw form feed: `{"sdk": {"workloadVersion": "10.0.201"}}\u{c}` and `{\u{c}"sdk": {}}`. The assertion sits inside `if let Ok(parsed) = parse_global_json(text)`. This commit makes parse_global_json return Err for both, so the body never runs. The trailing-comma document after the loop is also refused by the host-side parse, which has trailing_commas = false. The test would therefore pass whatever read_workload_settings returned, for example if it answered Silent instead of Unmodelled. Before the commit, the form-feed documents parsed and the Unmodelled assertion ran.

**Evidence.** tests.rs:1438-1454: `for text in ["...\u{c}", "{\u{c}\"sdk\": {}}"] { if let Ok(parsed) = parse_global_json(text) { assert_eq!(parsed.workloads, GlobalJsonWorkloads::Unmodelled, ..) } }`, then `let text = "{...,},}"; if let Ok(parsed) = parse_global_json(text) {..}`. global_json.rs:270 refuses the form feed before read_workload_settings is called at line 298.

**Suggested fix.** Delete the test. a_form_feed_or_a_nul_anywhere_is_a_syntax_error already pins that such a document is refused outright.

**Second reader.** Confirmed. Both looped documents contain a raw form feed, so parse_global_json returns Err at global_json.rs:270 and the `if let Ok` body never runs. The trailing-comma document is refused too: parse_global_json builds its Parser with trailing_commas = false, so parse_object goes on to parse_string at `}` and errors. No assertion in the test can execute, so it passes whatever read_workload_settings returns. The trailing-comma half was already empty before this commit; the commit emptied the form-feed half, which used to assert Unmodelled.

## 4. The message says deleting the check from modelled_version left every test green, but #1269's property test already fails on it

R4: tidiness. In `a97e29289`, at `crates/msbuild/src/sdk_resolver/global_json/tests.rs:1740`.

**What goes wrong.** Take the parent commit (3fecb25b2) and delete `|| uppercase_prerelease(text)` from `modelled_version`. The message says every test stays green. In fact `a_pin_is_accepted_exactly_when_its_spelling_is_modelled` (added by d7dcdcd26, #1269, earlier on this branch) fails on `11.0.100-RC.1`. `pin_accepted` is false, because `parse_sdk_block` makes its own `uppercase_prerelease` check. `pin_modelled` becomes true, because `modelled_version` now returns `Some` with feature band 1. The new unit row is still a more direct test of the directory side; only the stated 'before' is wrong. This is from reading the code: I did not run the mutation.

**Evidence.** Commit message: "so deleting `|| uppercase_prerelease(text)` from modelled_version left every test green". At a97e29289~1, global_json/tests.rs:1662 has `fn pin_modelled(version) { super::super::modelled_version(version).is_some_and(|parsed| parsed.feature_band() >= 1) }`. Lines 1740-1747 loop over `version_spelling::spellings("11.0.100")` and `spellings("8.0.400")` with `assert_eq!(pin_accepted(version), pin_modelled(version))`. `spellings` includes the suffix "-RC.1" (crates/oracle-harness/src/version_spelling.rs:100). `parse_sdk_block` refuses the pin independently at global_json.rs:507.

**Suggested fix.** Reword the message: no test of the directory listing covered the check, and only #1269's pin/directory agreement property noticed its removal. Or delete the 'left every test green' clause.

**Second reader.** Traced at a97e29289~1 (3fecb25b2). `a_pin_is_accepted_exactly_when_its_spelling_is_modelled`, from d7dcdcd26, is an ordinary non-ignored test. It loops over `version_spelling::spellings("11.0.100")`, which includes the suffix `-RC.1`, and asserts `pin_accepted == pin_modelled`. With `|| uppercase_prerelease(text)` removed from `modelled_version` only, the three numbers of `11.0.100-RC.1` pass, `prerelease_numbers_modelled("RC.1")` is true, and `SdkVersion::parse` admits upper case (`is_ascii_alphanumeric`). So `modelled_version` returns Some with feature band 1 and `pin_modelled` is true. `parse_sdk_block` still calls `uppercase_prerelease` itself, so `pin_accepted` is false and the assertion fails. The message's 'left every test green' is therefore false at the commit's own parent. It repeats the ticket's 'should leave every test green', which was written before #1269 landed on this branch. Only the message is wrong; the new unit row is still valid. I read the code and did not run the mutation.

## 5. Both commit messages say "(results below)" for the full suites, and no results follow

R4: tidiness. In `ccab0d0ad`, at `crates/msbuild/src/sdk_resolver/global_json/tests.rs:1850`.

**What goes wrong.** A reader of either message looks for the outcome of the borzoi-msbuild suite (and, for ccab0d0ad, the borzoi suite). Each message says the suites were run with "(results below)", then goes straight to the trailers. Nothing records whether they passed, failed or finished. The night's brief asks each commit to give the test groups run and their results.

**Evidence.** ccab0d0ad: "and the suites of borzoi-msbuild and borzoi\n(results below)." is followed only by the Co-Authored-By and Claude-Session lines. a97e29289: "and the borzoi-msbuild suite (results below). The ignored grid was not\nrun." is followed only by the same trailers.

**Suggested fix.** Put the suite results in both messages, or replace "(results below)" with a plain statement that the suite's result was not recorded.

**Second reader.** Both messages say '(results below)' for the full suites. In ccab0d0ad only the two trailers follow; in a97e29289 only 'The ignored grid was not run.' and the trailers follow. I found no outcome for the full suites in either message. a97e29289 does record a pass (624 cases) for the filtered sdk_directory_probe_diff tests, but not for the borzoi-msbuild suite. brief.md requires the commit body to give 'which test groups you ran and their results. Say plainly if something wasn't run.' The same dangling phrase appears in the earlier commits of this stack too, so it is not specific to these two.

## 6. A comment in hostfxr_resolved_sdk still says the exit status counts for nothing, but the reader now decides on it first

R4: tidiness. In `c249661ff`, at `crates/msbuild/tests/all/sdk_directory_probe_diff.rs:795`.

**What goes wrong.** A stray directory whose version part is past 2^64, under the pin `{}` on the SDK 10 host. The child dies of SIGABRT, and `read_host_outcome` returns 'no SDK' from the signal and standard error without reading the trace. Any other signal makes the run inconclusive and fails the oracle, even where the trace holds a real resolution line. The comment above the spawn says the opposite: that the exit status counts for nothing and only the trace counts. This commit made it untrue and left it in place.

**Evidence.** Lines 795-798: `// The stray SDK cannot run, so the exit status counts for nothing and only hostfxr's choice, in the trace, counts; but a child killed at its deadline may not have traced it.` Line 805: `read_host_outcome(output.status.signal(), &stderr, &text)`. Lines 826-828: `if signal.is_some() { return (signal == Some(SIGABRT) && stderr.contains(HOST_ABORT)).then_some(None); }`. The diff of c249661ff does not touch the comment.

**Suggested fix.** Narrow the comment: the exit code counts for nothing because the stray SDK cannot run, and only a signal, standard error and the trace are read.

**Second reader.** The comment at sdk_directory_probe_diff.rs:795-798 says the exit status counts for nothing and only the trace counts. The code below it passes output.status.signal() and standard error to read_host_outcome. Lines 826-828 return on any signal before the trace is read: SIGABRT with std::out_of_range gives 'no SDK', and any other signal gives None, which panics as inconclusive. The no-SDK answer also comes from standard error, not the trace. The commit's diff adds the signal check and leaves the comment as it was. The brief says comments must describe the code as it is now. Only the comment is wrong; the oracle's behaviour is as intended.

## 7. The reader's doc says the trace stops where no SDK resolves, but hostfxr writes the no-SDK line to the trace too and then traces the directory names again

R4: tidiness. In `c249661ff`, at `crates/msbuild/tests/all/sdk_directory_probe_diff.rs:821`.

**What goes wrong.** Pin `{"sdk":{"version":"9.0.100","rollForward":"latestFeature"}}` beside a stray directory named `x\nSDK path resolved to [x]\n`. No SDK resolves. hostfxr writes 'The command could not be loaded...' to standard error and to the trace file. It then lists the installed SDKs, which reads and traces every directory name a second time, after the outcome. So neither 'the trace stops' nor 'the names are traced ... before the outcome' holds on this path. The answer is still right, but only because standard error is checked before the trace. The doc gives a different reason, so someone reordering the two checks would be misled.

**Evidence.** Doc, lines 821-824: `Where none resolves, the trace stops and hostfxr says so on standard error ([`NO_SDK`]). Otherwise the outcome is the last trace line that starts [`RESOLVED`]: the names are traced while hostfxr reads them, before the outcome`. dotnet-runtime v10.0.12 trace.cpp, `trace::error`: after `err_print_line` it also calls `pal::file_vprintf(g_trace_file, format, trace_args)` when the trace file is not stderr. sdk_resolver.cpp, `print_resolution_error`: with a requested version it calls `sdk_info::print_all_sdks`, which goes through `get_all_sdk_infos` to `enumerate_sdk_paths`, which traces `Ignoring invalid version [%s]`. The sibling file global_json_host_field_diff.rs:101-103 reads NO_SDK from the trace, which contradicts 'the trace stops'.

**Suggested fix.** Replace the sentence with: where none resolves, hostfxr says so on standard error, which no directory name reaches, so that is read first. Limit 'before the outcome' to runs that resolve an SDK.

**Second reader.** Confirmed in the dotnet-runtime v10.0.12 source. trace::error writes to standard error and also to the trace file when that file is not stderr. So 'The command could not be loaded...' and what follows it are in the trace, and the trace does not stop where no SDK resolves. With a requested version, print_resolution_error calls print_all_sdks, then get_all_sdk_infos and enumerate_sdk_paths, which trace every directory name again after the outcome. global_json_host_field_diff.rs reads NO_SDK from that same trace. One part of the report is overstated: 'before the outcome' follows 'Otherwise' in the doc, so it can be read as covering only runs that resolve an SDK, where it is true. The clause 'the trace stops' is still false. The answer stays right because standard error is checked first, so this is a doc fault only.

## 8. The second NO_SDK marker is documented as starting a line on standard error, but hostfxr always indents it, so the marker and the assertion on it match nothing real

R4: tidiness. In `c249661ff`, at `crates/msbuild/tests/all/sdk_directory_probe_diff.rs:763`.

**What goes wrong.** Any pin that no installed SDK admits, under `dotnet --version`. hostfxr prints `      A compatible .NET SDK was not found.` with six leading spaces, so `line.starts_with(NO_SDK[1])` never matches; the first marker decides. The doc comment this commit rewrote says both strings are what hostfxr says 'from the start of a line'. The last assertion of `a_forged_host_line_is_no_outcome` checks an unindented line that hostfxr does not write on this path. The commit message admits the indentation, but the code does not.

**Evidence.** Lines 758-764: `/// What hostfxr says on standard error, from the start of a line, where it resolves no SDK: ... or none the pin admits.` above both strings. Lines 879-886 assert `read_host_outcome(None, &format!("{}\n", NO_SDK[1]), ...) == Some(None)`. dotnet-runtime v10.0.12 fx_muxer.cpp:1092 calls `resolve` with `false /*print_errors*/`, and line 1116 calls `resolver.print_resolution_error(host_info.dotnet_root, _X("      "))`, whose format is `%sA compatible .NET SDK was not found.\n`. Commit message: 'the second no-SDK marker ... is printed indented on this path, so detection rests on the first'.

**Suggested fix.** Delete NO_SDK[1], make NO_SDK a single string, and use it in the final assertion and in `forging_names`.

**Second reader.** Confirmed in v10.0.12. fx_muxer.cpp:1092 resolves with print_errors false, then calls print_resolution_error with a six-space prefix, and the format is '%sA compatible .NET SDK was not found.'. The unindented form needs resolve's own print_errors path, which `dotnet --version` does not take. So line.starts_with(NO_SDK[1]) never matches real host output here, and the first marker always decides. The doc this commit rewrote says both strings stand at the start of a line on standard error, which is false for the second. The final assertion of a_forged_host_line_is_no_outcome feeds an unindented line the host does not write. The commit message admits the indentation but the code does not. No verdict is wrong, because NO_SDK[0] is always printed first, so it is hygiene.

## 9. All three commit messages say the borzoi-msbuild suite's results are below, and no results follow

R4: tidiness. In `d011497d0`, at `commit messages of d011497d0, c249661ff and 3fecb25b2`.

**What goes wrong.** A reader of any of the three messages looks for the outcome of the crate's suite. Each message ends its test list with 'and the borzoi-msbuild suite (results below)' and then goes straight to the trailers (3fecb25b2 adds only that the ignored grid was not run). Whether the suite passed, or finished, is not recorded. The author's brief asks for 'which test groups you ran and their results' and to 'say plainly if something wasn't run'.

**Evidence.** `git show -s --format=%B d011497d0` ends: `(5 passed against the .NET 11 host; the ignored grid not run), and the borzoi-msbuild suite (results below).`, then a blank line, then `Co-Authored-By:`. c249661ff ends the same way: `not run), and the borzoi-msbuild suite (results below).` 3fecb25b2: `and the borzoi-msbuild suite (results below). The ignored grid (every_stray_sdk_directory_is_graded) was not run.`, then the trailers.

**Suggested fix.** When each pull request is cut, replace '(results below)' with the actual pass and fail counts, or drop the claim that the suite ran.

**Second reader.** The full messages of d011497d0, c249661ff and 3fecb25b2 each say 'the borzoi-msbuild suite (results below)'. Only the trailers follow, apart from 3fecb25b2's note that the ignored grid was not run. No pass or fail count, or statement that the suite finished, appears anywhere in them. The brief requires the body to give 'which test groups you ran and their results' and to say plainly if something wasn't run. a97e29289 and ccab0d0ad on the same branch have the same dangling phrase, so the fix should cover them too.

## 10. The doc of read_workload_settings still says the host-side parse skips a form feed

R4: tidiness. In `1b8aec522`, at `crates/msbuild/src/sdk_resolver/global_json.rs:388`.

**What goes wrong.** The comment explains the strict re-parse by saying the host-side parse is more lenient, "skipping a form feed, say". After this commit parse_global_json, the only caller, refuses any text with a form feed before calling read_workload_settings, so the stated example is false. It now contradicts the new doc on parse_global_json at lines 262-268 ("no form feed ... anywhere").

**Evidence.** global_json.rs:386-390: "must parse as `System.Text.Json` with trailing commas allowed parses it ([`parse_strict_json`]; the host-side parse is more lenient, skipping a form feed, say), or it is [`GlobalJsonWorkloads::Unmodelled`]". Lines 269-275 return Err on '\u{c}'. Line 298 is the only call to read_workload_settings.

**Suggested fix.** Delete the clause "; the host-side parse is more lenient, skipping a form feed, say".

**Second reader.** Confirmed. The doc of read_workload_settings (global_json.rs:386-390) says the host-side parse is more lenient, 'skipping a form feed, say'. Its only caller is parse_global_json (line 298), which now returns Err on any form feed at line 270, so that example is false and contradicts parse_global_json's own new doc. Parser::skip_ws would still skip a form feed, but no such text reaches it through the host-side parse. The stack's note about not editing read_workload_settings was there to avoid a conflict with PR 1795; it does not make the comment true. This is a comment only, with no effect on behaviour.

## 11. The documented lists of UnsupportedLayout declines omit the new toolset-shape decline

R4: tidiness. In `d65f09cd5`, at `crates/msbuild/src/sdk_resolver.rs:194`.

**What goes wrong.** locate_dotnet_sdk with packages folder `<tmp>/other/sdk/10.0.100` and reference `Sdks/1.0.0`, where the package is restored and has regular Sdk.props and Sdk.targets. It now returns UnsupportedLayout. The function's "Failure modes" section lists each cause of UnsupportedLayout (missing Sdk.props/targets, missing NuGet directory, relative NuGet folder, unmodelled sdk/ entry name, entry assemblies, foreign root), and this case matches none of them. Read as written, the doc says the package resolves. The workloads module header likewise lists when the auto-import locator declines, and omits a pack folder of this shape.

**Evidence.** sdk_resolver.rs:194-207 lists the causes with no mention of a served root shaped `.../sdk/<x>/Sdks/<y>/Sdk`. The new decline is at sdk_resolver.rs:514 (`Some(root) => not_toolset_shaped(root)`). workloads.rs:95-101 ("The auto-import locator also declines unless ...") ends at the special-file case, while workloads.rs:371 adds `super::not_toolset_shaped(folder)?`.

**Suggested fix.** Add one clause to each list, for example "or NuGet serves a directory of the running SDK's own shape (`not_toolset_shaped`)".

**Second reader.** Confirmed as a documentation omission. nuget_served now returns UnsupportedLayout through not_toolset_shaped (sdk_resolver.rs:514) for a restored package with a regular Sdk.props and Sdk.targets. The 'Failure modes' list on locate_dotnet_sdk names every other cause of UnsupportedLayout that I found in that path, but not this one. The auto-import paragraph in the workloads.rs header also omits the new decline at line 371. Two things soften it. The commit does document the decline on SdkPaths::root in lib.rs and on not_toolset_shaped. The workloads header was already incomplete, since it omits the MSI-install decline. The decline itself is sound and intended, so only the docs are at fault.

