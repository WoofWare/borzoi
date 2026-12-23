# Fix what the review found in `lsp-project-refs`

Stack `fix-lsp-project-refs`. Branch: `claude/night/fix-lsp-project-refs`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-project-refs.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-project-refs` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-project-refs
    git switch -c claude/night/fix-lsp-project-refs FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-project-refs`, so the coordinator knows you have finished.

## 1. render_inexact_reference gives the user false causes for two references this commit makes, or leaves, inexact

R2: wrong on contrived input. In `30be6938c`, at `crates/lsp/src/project_deferral.rs:877`.

**What goes wrong.** (a) An F# entry with `<ProjectReference Include="../Vb/Vb.vbproj" ExcludeAssets="compile" />`. `compile_edge_kind` now answers no edge and inexact, because the output alone reaches a target that is not F#. Before this commit it was exact None and nothing was reported. No field is Unknown, no known-metadatum phrase applies, and the last phrase is only for C#. `parts` is therefore empty and the user is told the reference "turns on metadata the evaluator could not resolve", though every metadatum is known. (b) An F# entry with `<ProjectReference Include="../Lib/Lib.csproj"><IncludeAssets Condition="'$(MSBuildStartupDirectory)' != ''">all</IncludeAssets></ProjectReference>`. IncludeAssets is Unknown, so the reaches are {output and flow, output alone}. The F# probe's edge is OutputOnly (inexact), so the message adds "a C# project whose own output alone the build references". Here the build references the output and everything that flows through it. In both cases the message should state only what is known.

**Evidence.** workspace.rs `edge_under`: `(true, false) if is_entry && fsharp => Some(EdgeKind::OutputOnly), _ => None`, and `exact = ... reaches.iter().all(|&r| r == reach_of(edge))`, so a .vbproj with a known blocked flow is `{None, inexact}`. The old code returned `CompileContribution::exact(blocked)` with `blocked == None` for it. project_graph.rs:43 and `classify`: `.vbproj` is `ProjectKind::Other`. project_deferral.rs:873-889: the phrase is gated on `classify(&item.include) == ProjectKind::CSharp && compile_edge_kind(&as_fsharp, true).edge == Some(OutputOnly)`. It tests `.edge` only and never `.exact`. It is followed by `if parts.is_empty() { parts.push("metadata the evaluator could not resolve") }`. The tests in project_deferral/tests.rs cover a C# target with known metadata only, and no `Other` target.

**Suggested fix.** Emit the "own output alone" phrase for any target that is not F# (reworded from "a C# project"), and only when no asset filter is unresolved or unread (`what` and `unread_lists` are both empty). Add the .vbproj row and the unknown-IncludeAssets C# row to the existing test.

**Second reader.** I could not refute either half; read, not run. (a) For a .vbproj entry edge with ExcludeAssets="compile", reaches is {(true,false)}. edge_under gives None because the target is not F#, so the result is {None, inexact}. The parent commit returned exact(blocked) with blocked=None, so nothing was reported. In render_inexact_reference no field is Unknown and there is no unmodelled metadata. ReferenceOutputAssembly and OutputItemType are absent, and the asset list is ASCII. The last phrase requires ProjectKind::CSharp, and .vbproj is Other. So parts is empty and the fallback says 'metadata the evaluator could not resolve', which is false. deferrals calls it for every inexact kept reference with no filter on target kind. (b) The undecided child gate makes IncludeAssets Unknown, so reaches is {(true,true),(true,false)}. The F# probe's edge is OutputOnly but inexact. The code tests only .edge, so it adds 'a C# project whose own output alone the build references' beside the correct IncludeAssets phrase. The value there is 'all' and the gate is true in a real build, so the build references everything. The ticket asked for a true phrase for the new inexact cases. The decline itself is sound; only the stated cause is wrong, and the inputs are contrived.

## 2. The oracle's doc says ReferencePath's FullPath is the file the build references; for F# and C# project references the compiler is given a different file

R3: a test checks less than it claims. In `00ef5fe0f`, at `crates/lsp/tests/all/reference_set_msbuild_diff.rs:330`.

**What goes wrong.** Take any fixture where App references the F# project Lib at net10.0, such as fs-copied-output or fs-chain. ReferencePath's FullPath is Lib/bin/Debug/net10.0/Lib.dll. The build passes fsc `-r:Lib/obj/Debug/net10.0/ref/Lib.dll`, because ProduceReferenceAssembly defaults to true for a .fsproj from net7.0. The new path comparison therefore proves that we name the producer's implementation output, not the file the compiler reads. The doc comment claims the second, and the module's list 'What the comparison does not see' doesn't mention the swap. The parent commit's comment explained why the swap was harmless for identities. This commit replaced that explanation with a file claim that is false for project references.

**Evidence.** Lines 330-333: '`ReferencePath` ... is the item fsc's command line is derived from, before `ReferencePathWithRefAssemblies` swaps an item for its reference assembly where one exists: its `FullPath` is the file the build references.'

SDK 10.0.401:
- Microsoft.NET.TargetFrameworkInference.targets:282 sets ProduceReferenceAssembly=true when the extension is .fsproj and TargetFrameworkVersion >= 7.0.
- Microsoft.Common.CurrentVersion.targets:327 sets TargetRefPath to $(IntermediateOutputPath)ref/<TargetFileName>.
- Line 2276 of the same file puts that path in the item's ReferenceAssembly metadata.
- Lines 2544-2545 build ReferencePathWithRefAssemblies from %(ReferenceAssembly).
- FSharp/Microsoft.FSharp.Targets:394 passes References="@(ReferencePathWithRefAssemblies)" to Fsc.

The 'What the comparison does not see' section (lines 73-86) lists only C# project files, contents and version unification.

**Suggested fix.** Narrow the claim. Say that FullPath is the resolved file before the swap (a project's implementation output). Add a bullet to 'What the comparison does not see': the reference assembly (obj/<config>/<tfm>/ref/) that the compiler is given in place of a project's output.

**Second reader.** Confirmed in SDK 10.0.401. Microsoft.NET.TargetFrameworkInference.targets:282 sets ProduceReferenceAssembly=true for a .fsproj at net7.0 or later. Microsoft.Common.CurrentVersion.targets:327 makes TargetRefPath obj/<config>/<tfm>/ref/<name>.dll, and line 2276 attaches it as ReferenceAssembly metadata. Lines 2544-2546 build ReferencePathWithRefAssemblies from that metadata, and FSharp/Microsoft.FSharp.Targets:394 passes that list to Fsc as References. No fixture sets ProduceReferenceAssembly or CompileUsingReferenceAssemblies to undo this. So for a net10.0 F# project reference, the compared bin/Debug/net10.0/Lib.dll is not the file fsc is given.

The doc sentence does mention the swap, but it then concludes that FullPath 'is the file the build references'. It never says that every project reference in these fixtures is swapped. 'What the comparison does not see' omits it too. The parent's comment on why the swap was harmless for identities was removed.

The comparison itself is sound, and the commit's stated claim (our list against ReferencePath) is true. Only the description of what the oracle proves is too strong, so narrowing the doc is enough. I read the targets and did not observe an fsc command line; FscCommandLineArgs from one fixture would show it directly.

## 3. The identity property says "the same bytes" but compares paths by components, so it cannot see a trailing separator being collapsed

R3: a test checks less than it claims. In `4edd90e93`, at `crates/lsp/src/semantic.rs:5507`.

**What goes wrong.** Take a = "/w/App.fsproj" and b = "/w/App.fsproj/". Suppose ProjectId::new gave them one identity, for example by keying a refused spelling with path_dedup_key on Linux instead of PathKey::spelt. full_path accepts a and refuses b, so the property should fail. The escape clause `a == b` is PathBuf equality, which compares components and ignores a trailing `/`, a `//` and an inner `.`. It is true for this pair, so the assertion passes. The property is therefore blind to the trailing-separator class, the first case in the ticket. Only the three fixed spellings in the unit test catch it. That unit test's `assert_eq!(id.as_path(), Path::new(spelt), "… is kept as spelt")` has the same weakness: it would pass if as_path() were "/w/App.fsproj" for the two trailing-separator spellings.

**Evidence.** semantic.rs:5505-5509: `if ProjectId::new(&a) == ProjectId::new(&b) { prop_assert!((full_a.is_ok() && full_b.is_ok()) || a == b, …) }`, where `a` and `b` are PathBufs from `spell`. The doc above it says "or they are the same bytes". std's path.rs has `impl PartialEq for PathBuf { fn eq(&self, other) { self.components() == other.components() } }`, and the same for Path. This repo's path_dedup_key doc says so too: `Path`'s `==` reads `a//b`, `a/./b` and `a/b/` as `a/b`. The commit message claims "sharing an identity needs both accepted or equal bytes".

**Suggested fix.** Compare bytes: `a.as_os_str() == b.as_os_str()` in the property, and `id.as_path().as_os_str() == OsStr::new(spelt)` in the unit test.

**Second reader.** Traced and not refuted. `spell` returns PathBufs, and std's PartialEq for PathBuf compares components, so `a == b` is true for `/w/App.fsproj` and `/w/App.fsproj/`. If ProjectId::new merged that pair, the first assertion would pass through `a == b`. The as_path assertion looks only at the accepted `a`, and the last one needs both accepted. So the property cannot see a merge that differs only by a trailing `/`, `//` or inner `.`, although its doc and the commit say "the same bytes". The unit test's assert_ne! does catch `/w/App.fsproj/` and `/w/App.fsproj//`, so the class is not wholly unguarded. Its as_path assert_eq! has the same component-equality weakness. The product code is correct; only the test claims more than it checks.

## 4. MUST_COMMIT omits two cells its comment says it holds

R3: a test checks less than it claims. In `fd9fb6e4e`, at `crates/lsp/tests/all/same_name_unification_diff.rs:276`.

**What goes wrong.** The comment says the controls include "the first side's own type wherever we keep it". The env keeps both sides in the two `equal-version differ-token` configs, and the manifest records the first side's own type as agreeing in both. Neither `low-first equal-version differ-token OnlyLow` nor `high-first equal-version differ-token OnlyHigh` is in the list. If the env started declining those two, the must-commit check would stay quiet. Only the manifest would move, and a BORZOI_UPDATE_MANIFESTS run would accept that without the control objecting.

**Evidence.** MUST_COMMIT (lines 279-289) has the first side's own type for differ-version differ-token (both orders), equal-version same-token (both orders), high-first differ-version same-token and high-first refasm-beside-impl, but no equal-version differ-token entry. The manifest has `low-first equal-version differ-token … kept Low,High | OnlyLow=Shared:Shared.OnlyLow:type ours agree` and `high-first equal-version differ-token … kept High,Low | … OnlyHigh=Shared:Shared.OnlyHigh:type ours agree`.

**Suggested fix.** Add those two strings to MUST_COMMIT, or narrow the comment to say the list is a sample of the agreeing cells.

**Second reader.** Traced and not refuted. The comment says MUST_COMMIT holds "the first side's own type wherever we keep it". The manifest shows both sides kept and `ours agree` for `low-first equal-version differ-token OnlyLow` and `high-first equal-version differ-token OnlyHigh`, and neither is in the list. If the env began declining them, missing_controls would stay empty. Decline is not a failure and those cells are not pinned in KNOWN_WRONG, so only the exact manifest would object, and a BORZOI_UPDATE_MANIFESTS run would accept the change. The effect is small, because the manifest still fails an ordinary run and other cells keep the grid from being vacuous. The label should be R3, not R4: the control checks less than its comment claims.

## 5. OutputItemType's capture is tested only as an attribute; the by-value gate test was not extended to it

R3: a test checks less than it claims. In `30be6938c`, at `crates/msbuild/tests/all/fsproj_project_reference_read_diff.rs:1263`.

**What goes wrong.** Change the capture of `output_item_type` to read only the attribute, or to ignore a child element's Condition. `<ProjectReference Include="../Lib/Lib.fsproj"><ReferenceOutputAssembly>false</ReferenceOutputAssembly><OutputItemType>Reference</OutputItemType></ProjectReference>` then goes back to an exact None while the build references Lib, and no test in the diff fails. `a_metadatum_gate_the_walk_cannot_decide_leaves_the_metadatum_unknown` says it covers every metadatum "read by value", but its list still holds the old four.

**Evidence.** `const BY_VALUE: [&str; 4] = ["ReferenceOutputAssembly", "IncludeAssets", "ExcludeAssets", "PrivateAssets"]`, and `value_of` has no OutputItemType arm. The only capture assertions for the new field are crates/msbuild/src/tests.rs:5045 and 5049, for `OutputItemType="Reference"` as an attribute and for absent. The live fixture `fsharp_output_item_type_matches_msbuild` also writes only attributes, and the workspace.rs property test builds `ResolvedItem`s by hand. The sibling test `project_reference_carries_include_and_private_assets` says "Both metadata spellings must be captured" and checks both for the asset lists.

**Suggested fix.** Add "OutputItemType" to `BY_VALUE` and to `value_of`. That covers the child-element form, the undecided gate and the literal-gate controls.

**Second reader.** I could not refute this. BY_VALUE in a_metadatum_gate_the_walk_cannot_decide_leaves_the_metadatum_unknown still lists four names, and value_of has no OutputItemType arm, though its doc speaks of metadata 'read by value' generally. The only capture assertions for output_item_type are in crates/msbuild/src/tests.rs, for the attribute form and for absent. The child-element OutputItemType rows there are item-definition defaults, which take another path. The live fixture writes attributes only, and the LSP tests build ResolvedItem by hand. I found no test that reads output_item_type from a child element or under a gate. The code is correct today, because the capture goes through the shared resolve_string_metadata. So this is a small coverage gap, not a wrong answer.

## 6. The commit message cites two installed SDKs as evidence about the targeting-pack choice, but both bundle the same pack version

R4: tidiness. In `00ef5fe0f`, at `crates/lsp/tests/all/reference_set_msbuild_diff.rs:28`.

**What goes wrong.** The message says the issue's worry, that our locator's highest installed targeting pack differs from the one MSBuild's SDK names, 'did not show with SDKs 10.0.112 and 10.0.401 installed here'. Both SDKs bundle Microsoft.NETCore.App.Ref 10.0.12 and both name TargetingPackVersion 10.0.12. There was only one net10.0 pack to choose, so no fixture could have shown the difference. If a root held 10.0.12 and 10.0.13 and MSBuild's SDK named 10.0.12, resolve_framework would still take 10.0.13. A reader who closes #1531 on this message would believe that case had been tested.

**Evidence.** In the nix store, packs/Microsoft.NETCore.App.Ref holds only 10.0.12 under both dotnet-sdk-10.0.401 and dotnet-sdk-wrapped-10.0.112. The net10.0 entry of Microsoft.NETCoreSdk.BundledVersions.props has TargetingPackVersion="10.0.12" in both. flake.nix:214-217 combines exactly those two feature bands (sdk_10 and sdk_10_0_1xx). The doc of crates/lsp/src/project_assets/framework.rs::resolve_framework says 'This is *not* full MSBuild rollForward logic — it just picks the highest locally-available pack'. The module doc at line 28 names 'a framework pack of another patch release' as a case the file comparison is for, and no fixture offers one.

**Suggested fix.** Reword the message: both installed SDKs bundle the 10.0.12 pack, so the choice between patch releases was not exercised. Say the same in one line under 'What the comparison does not see', and leave that part of #1531 open.

**Second reader.** The facts check out. Microsoft.NETCoreSdk.BundledVersions.props gives net10.0 TargetingPackVersion 10.0.12 in both SDK 10.0.112 and SDK 10.0.401. The combined devshell root holding exactly those two SDKs has a single Microsoft.NETCore.App.Ref pack, 10.0.12. resolve_framework treats the SDK's packs as authoritative and takes the highest one with the TFM, so there was only one candidate and no difference could have appeared. The fixtures also have no global.json, so only one of the two SDKs would have run MSBuild.

The message's sentence is literally true and limited to 'installed here'. But it offers the two SDKs as evidence about the pack choice, and they are none. That makes it a misleading commit message, not a code or test defect.

The report goes too far in saying part of #1531 must stay open. The issue asked for a planted fault using either another patch's pack 'where the devshell has one' or a stale output, and the copied-output test meets the second. Rewording the message, plus an optional doc line, is enough.

## 7. Two doc sentences don't match the new comparison: 'only an identity comparison sees' and 'read once'

R4: tidiness. In `00ef5fe0f`, at `crates/lsp/tests/all/reference_set_msbuild_diff.rs:1177`.

**What goes wrong.** 1. The doc of fsharp_multi_target_ref_version_matches_msbuild says that choosing the net8.0 output is a mistake 'which only an identity comparison sees'. The comparison now also holds canonical paths, so bin/Debug/net8.0/MultiLib.dll against bin/Debug/net10.0/MultiLib.dll diverges by file even when the versions are equal.
2. The new 'Contents' bullet says that two sides naming one path name one file, 'read once'. Each side reads the file for itself, and our side does so after the sidecar has run.

**Evidence.** Lines 1177-1178: 'the other one has the right name and the wrong identity, which only an identity comparison sees'. The commit leaves this unchanged, while Reference (lines 220-227) now carries `file`.

Line 77: '**Contents**: two sides naming one path name one file, read once.' Reference::of calls manifest_identity(dll), which calls host_fs::read. It is called once per item in build_and_msbuild_references and again per DLL in our_references, both from both_references.

**Suggested fix.** Delete 'which only an identity comparison sees' and delete ', read once'.

**Second reader.** Both sentences are inaccurate at the head.

1. The doc of fsharp_multi_target_ref_version_matches_msbuild still says that choosing the net8.0 output is a mistake 'which only an identity comparison sees'. Reference now also carries the canonical path for File references, so bin/Debug/net8.0/MultiLib.dll against bin/Debug/net10.0/MultiLib.dll diverges by file even with equal identities. The sentence was true at the parent, and this commit made it stale.

2. The Contents bullet says 'read once'. Reference::of calls manifest_identity, which calls host_fs::read (a plain std::fs::read with no cache). It runs for each item in build_and_msbuild_references and again for each DLL in our_references, after our_reference_dlls has run. A file shared by both sides is therefore read twice.

Neither affects what the test checks. This is comment wording only.

## 8. The comment on `kept` still says the compiler never resolves through a dropped reference, which this commit's grid disproves

R4: tidiness. In `fd9fb6e4e`, at `crates/lsp/src/semantic.rs:4895`.

**What goes wrong.** References are Shared 1.0.0.0 then Shared 2.0.0.0, both unsigned (the grid's `low-first differ-version same-token` cell). The mask drops the 1.0.0.0 DLL. FCS binds the name `Shared` to that dropped DLL: OnlyLow, Both and Both.FromLow resolve there, and OnlyHigh is FS0039. The comment about 40 lines below the edited call site gives the opposite as the reason harnesses must hand FCS the `kept` list. A reader who follows it will conclude that filtering by `kept` cannot hide a wrong answer, which is the masking #1530 was filed about. The commit message says the doc comment and the call site now say what the grid found; this third statement of the old rule in the same function was missed.

**Evidence.** semantic.rs:4895-4900 at the head: "A caller that hands these references on (the differential harnesses hand them to FCS) must pass *this* list: a reference we dropped is one the compiler's importer never resolves through, so passing the raw list makes the other side read an assembly we do not have." The new manifest line for `low-first differ-version same-token` reads: `kept High | OnlyLow=Shared:Shared.OnlyLow:type ours decline; OnlyHigh=error FS0039 ours WRONG (#1530)`. The new doc on unified_reference_keep_mask says FCS binds "the *first* DLL of that name in the list, whatever the versions and tokens".

**Suggested fix.** Delete the clause "a reference we dropped is one the compiler's importer never resolves through, so". Keep the measured reason (FCS not terminating on the raw list), and add that a harness passing `kept` cannot see a wrong drop, which `same_name_unification_diff` grades.

**Second reader.** Traced and not refuted. In build_env_from_dll_paths, the comment on `kept` still says "a reference we dropped is one the compiler's importer never resolves through". The manifest line `low-first differ-version same-token` has `kept High`, while FCS resolves Shared.OnlyLow, Both and Both.FromLow in the dropped Low DLL and gives FS0039 for OnlyHigh. The commit rewrote the doc on unified_reference_keep_mask and the call-site comment in the same function, and it says those comments now say what the grid found. This third statement was missed and contradicts them. It is a comment only; the measured reason beside it (FCS not terminating on the raw list) still stands.

## 9. Two comments list why a framework name is declined and leave out the round-trip rule

R4: tidiness. In `d6506af01`, at `crates/lsp/src/project_assets/error.rs:47`.

**What goes wrong.** A project-kind entry has framework `.NETFramework,Version=v10.0`. It parses, is a specific framework, has no profile, and has the short folder name `net10.0`. short_framework_name still returns None, because `net10.0` parses back to .NETCoreApp, so the read fails with ProjectRefFrameworkUnconverted. The variant's doc gives four causes and none applies. `N.E.T,Version=v4.8`, which closure.rs's own test expects to raise this error, is the same. The doc on the test converts_exactly_where_nuget_does also says every declined name is one "that NuGet cannot convert, carries a profile, or names no specific framework". That is false for the `.NETFramework,Version=v10.0` row in its own grid, which NuGet does convert.

**Evidence.** error.rs:47-51: "it does not parse, names no specific framework, carries a profile, or has no short folder name." tfm.rs:130-132 has the test doc quoted above, while the test body accepts a fourth reason, `NuGetFramework::parse(&short).ok().as_ref() != Some(&n)`. The function ends with `(NuGetFramework::parse(&short).ok()? == framework).then_some(short)`.

**Suggested fix.** Add "or has a short name NuGet parses back to another framework" to both comments. In error.rs, the list could instead be deleted, since it already links to short_framework_name, whose doc is complete.

**Second reader.** Traced and not refuted. `.NETFramework,Version=v10.0` parses, is a specific framework and has no profile. digit_concat falls back to dotted form for a part over 9, so its short name is `net10.0`. That parses back to .NETCoreApp 10.0, so the final equality in short_framework_name fails and it returns None. The doc on ProjectRefFrameworkUnconverted lists four causes and none applies; closure.rs's own test raises this error for `N.E.T,Version=v4.8`, which has the same gap. The doc on converts_exactly_where_nuget_does gives three reasons, while its body accepts the failed round trip as another and its grid contains the v10.0 row. The doc on short_framework_name and the commit message are complete, and the error doc links to the former, so this is only two incomplete comments.

## 10. The commit message says ReferenceOutputAssembly=" " is still answered as exact Full, but the attribute form is answered correctly

R4: tidiness. In `30be6938c`, at `crates/msbuild/src/evaluator/item_pass.rs:4928`.

**What goes wrong.** `<ProjectReference Include="../Lib/Lib.fsproj" ReferenceOutputAssembly=" " />` on an entry edge. The message's "Left out" paragraph says this spelling "is still read as empty by resolve_string_metadata" and "is still answered as exact Full". The code reads it as `Known(Some(" "))`. `compile_edge_kind` then gives direct=false, restored=true, so no edge and inexact, which agrees with the probe the message quotes (Deep and not Lib). Only a child element whose body trims to nothing, such as `&#32;`, is still read as empty.

**Evidence.** In `resolve_string_metadata`, the attribute branch ends in `finalize_metadata_value(...)`, documented "No trim here", and the closing match clears only `Some(v) if v.is_empty()`. The `raw.trim().is_empty()` reset to `Known(None)` is inside the `for child in children` loop only. workspace.rs: `msbuild_boolean(" ") != Some(true)`, and `nuget_keeps_reference(" ")` is `Some(true)` because the trimmed value is empty.

**Suggested fix.** Narrow the "Left out" sentence to a child element whose body is whitespace alone (`<ReferenceOutputAssembly>&#32;</ReferenceOutputAssembly>`), and drop the attribute example.

**Second reader.** I could not refute this. In resolve_string_metadata the attribute branch reads the source text through document::attribute, which normalises nothing. It then finalises with no trim, and the closing match clears only a value that is_empty(). So ReferenceOutputAssembly=" " is Known(Some(" ")). The trim().is_empty() reset is only in the child-element loop. compile_edge_kind then gives direct=false, because " " is not an MSBuild true, and restored=true, because it trims to empty. That is no edge and inexact, which fits the probe the message quotes (Deep and not Lib). The commit message's statement that this attribute spelling is read as empty and answered exact Full is false. It is true only of a child element whose body is whitespace alone, such as &#32;. The code is better than the message says, so only the text is wrong.

## 11. Four doc comments still say a contribution is inexact only because of unresolved or unmodelled metadata

R4: tidiness. In `30be6938c`, at `crates/lsp/src/project_deferral.rs:176`.

**What goes wrong.** A reader of `may_lack_reference_edges`, `DeferredCapability::CompleteReferenceSet`, `GraphRefTargets::incomplete` or `graph_doubt_edges` is told that a node is marked incomplete only when metadata could not be resolved (or, in the first two, is unmodelled). After this commit, fully known metadata also marks it: `ReferenceOutputAssembly=" true "`, `OutputItemType="Reference"`, or a C# entry edge with `ExcludeAssets="compile"`.

**Evidence.** project_deferral.rs:176-178: "a kept reference's compile contribution turns on metadata the evaluator could not resolve, or on significant P2P metadata the walk does not model". project_deferral.rs:270-272 says the same. semantic.rs:3647: "or a kept reference's contribution turns on metadata the evaluator could not resolve". semantic.rs:3988: "or their contribution turns on metadata the evaluator could not resolve". The commit updated the matching sentence on `ProjectNode::references_incomplete` in project_graph.rs and on `CompileContribution`, but not these four.

**Suggested fix.** In each of the four, replace the list of reasons with "a kept reference's compile contribution is inexact (`workspace::CompileContribution::exact`)".

**Second reader.** I could not refute this. At the head all four comments still give the old reasons. may_lack_reference_edges and CompleteReferenceSet say unresolved or unmodelled metadata. GraphRefTargets::incomplete and graph_doubt_edges say only metadata the evaluator could not resolve. After this commit an entry edge with the fully known values ReferenceOutputAssembly=" true ", OutputItemType="Reference", or ExcludeAssets="compile" on a C# target is also inexact and marks the node incomplete. The commit updated the matching text on ProjectNode::references_incomplete and CompileContribution but not these. The first comment links to CompileContribution::exact, which has the right reasons, but its own sentence is still incomplete. No behaviour is affected.

