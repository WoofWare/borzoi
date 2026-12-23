# Fix what the review found in `msbuild-evaluator-reads`

Stack `fix-msbuild-evaluator-reads`. Branch: `claude/night/fix-msbuild-evaluator-reads`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-evaluator-reads.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-evaluator-reads-yhwehx` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-evaluator-reads-yhwehx
    git switch -c claude/night/fix-msbuild-evaluator-reads FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-evaluator-reads`, so the coordinator knows you have finished.

## 1. The older environment-collision append test can no longer fail for the rule it names

R3: a test checks less than it claims. In `7571b3023`, at `crates/msbuild/src/with_imports_tests/defines_uncertain.rs:126`.

**What goes wrong.** `an_append_to_a_define_the_environment_holds_unseen_makes_defines_uncertain` evaluates `<DefineConstants>$(DefineConstants);B</DefineConstants>` under `DefineConstants=A`, `DEFINECONSTANTS=C`. Its doc says "The append's read is not the SDK-free view, so it doubts the set", which is the `!self.env_property_names.contains("defineconstants")` clause of `State::self_append_reads_the_sdk_free_view`. Since this commit, `State::new` raises `define_constants_uncertain` for every disagreeing pair before the walk starts. Delete that clause and the test still passes, where before this commit it failed. It is the only unit test that puts disagreeing spellings behind an append. The new oracle row with an append body has the same collision, so it is masked too. The clause still decides cases the new flag does not cover: with a single spelling `DefineConstants=A`, an SDK `<DefineConstants>` write the walk refuses unbinds the name, and the body's append then reads it undefined. Nothing tests that case.

**Evidence.** evaluator.rs:1930-1934 computes `define_constants_collide`, and :2041 sets `define_constants_uncertain: define_constants_collide`. evaluator.rs:3756-3758 is `self.walk_opaque.is_none() && !self.env_property_names.contains("defineconstants")`. The test's only assertion is `parsed.define_constants_uncertain`. The cause could not tell the two apart either, because `State::new` pushes the same `Diagnostic(UndefinedProperty { name: "DefineConstants" })` the append's read would. Searching crates/ for DEFINECONSTANTS finds only this test, the two new unit tests and the new oracle row. The refused-write path unbinds at evaluator.rs in the `expansion.had_unsupported` arm (`state.lookup.unbind(&name)`).

**Suggested fix.** Delete the old test, since the new one covers what it asserts. Or retarget it to a single `DefineConstants=A` with an SDK write the walk refuses before the body's append, which is the case the clause still decides.

**Second reader.** I could not refute this. State::new now sets define_constants_uncertain to define_constants_collide (evaluator.rs:1930-1941, 2041). For DefineConstants=A with DEFINECONSTANTS=C and no caller global, that is true before the walk starts. The old test's only assertion is parsed.define_constants_uncertain, so it passes even if the env_property_names clause of self_append_reads_the_sdk_free_view (evaluator.rs:3757) is deleted. The walk_opaque half has its own test just above; the environment half has none. The new unit tests and the new oracle row either have the same collision, bind the name, or use an agreeing, promoted value, so none of them reaches the clause. The other define-axis harnesses I checked pass a scrubbed oracle_environment() and do not set DefineConstants. The clause is still live: a single DefineConstants=A is recorded in env_property_names, a refused SDK write unbinds the name (the had_unsupported arm), and the body's append then reads it undefined, where only this clause raises the flag. The product is not wrong; an existing guard lost its only test. Deleting the clause and running the borzoi-msbuild suite would confirm it.

## 2. CI's rustdoc gate fails: the public THIS_FILE_NAMES doc links to a crate-private function

R4: tidiness. In `1fcdb897f`, at `crates/msbuild/src/properties/mod.rs:526`.

**What goes wrong.** Run CI's lint step `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items`. With `test-support` on, `THIS_FILE_NAMES` is publicly re-exported and its doc links to the `pub(crate)` function `this_file_seeds`. `rustdoc::private_intra_doc_links` fires even under `--document-private-items`, and `-D warnings` makes it an error. The step fails from this commit to the head of the branch. It should pass, because this step gates every pull request.

**Evidence.** properties/mod.rs:525-528: "The names of the `MSBuildThisFile*` reserved properties, as [`this_file_seeds`] binds them" sits on `pub const THIS_FILE_NAMES`. `this_file_seeds` is `pub(crate) fn`. test_support.rs:172 has `pub use crate::properties::THIS_FILE_NAMES;`, and lib.rs:34-35 has `#[cfg(feature = "test-support")] pub mod test_support;`. .github/workflows/ci.yml:174 runs the command above. The later commit 17ac724b5 says so in its own message: "with --all-features it fails on `THIS_FILE_NAMES`'s link to the private `this_file_seeds`, which the #1043 commit below introduced". It leaves the failure unfixed. crates/sema/src/resolve/model.rs:4554-4561 already carries an `allow` for this same situation.

**Suggested fix.** In the #1043 commit, write the name as plain code (`this_file_seeds`, no square brackets) in the doc of `THIS_FILE_NAMES`.

**Second reader.** I found no guard that prevents this. At the head, properties/mod.rs:524-527 has `pub const THIS_FILE_NAMES`, whose doc links [`this_file_seeds`], and that function is `pub(crate)` (line 557). test_support.rs:172 re-exports the const publicly, and lib.rs makes `test_support` a public module under `test-support`, which --all-features turns on. borzoi-msbuild has no `allow(rustdoc::private_intra_doc_links)` and no [lints] table; only cst's lib.rs:9 and sema's model.rs:4560 carry one, for this same situation. ci.yml:174 runs the exact command with -D warnings and --all-features. I did not run rustdoc, but the author did: 17ac724b5's message says the --all-features doc build fails on this link and blames the #1043 commit. No later commit fixes it. The night brief's doc command omits --all-features, which is why the per-ticket check passed. AGENTS.md and CI both require the flag. No answer borzoi gives is wrong, so R4 stays, but the pull request can't pass CI until it is fixed.

## 3. The corrected `UnsupportedLayout` doc is still false, and two copies keep the list it corrects

R4: tidiness. In `17ac724b5`, at `crates/msbuild/src/sdk_resolver.rs:99`.

**What goes wrong.** The commit says the `UnsupportedLayout` doc is corrected. The new text still opens "The SDK is a resolver-backed locator (the workload locators) and was recognised" and says the `workloads` module doc "lists them all". Resolving an ordinary SDK such as `Microsoft.NET.Sdk` returns the same variant when its directory has no regular `Sdk.props`, when `sdk/` holds an oddly named version directory, or when the NuGet folder is relative. None of those is a locator, and none is in the `workloads` list. The false claim the commit set out to remove (a workload set and an install-state pin always decline) also remains in the two docs of the diagnostic this error becomes.

**Evidence.** sdk_resolver.rs:333, 399, 491 and 508 return `UnsupportedLayout` for ordinary or NuGet SDKs, and `resolve_sdk`'s own doc at line 195 lists those cases. diagnostic.rs:183-187 still says "a workload set, an install-state pin, ambiguous manifest versions, a user-local install we weren't given a root for". lib.rs:165-169 still says "the SDK is a resolver-backed locator whose on-disk state is outside the layout envelope we can resolve exactly (workload sets, install state, ambiguous manifest versions, …)". The module doc of sdk_resolver/workloads.rs says a workload set and the install state's manifests are applied, and only uncertified ones decline.

**Suggested fix.** Cut all three docs down to "the resolver recognised the SDK but cannot say exactly what MSBuild would load; `reason` says why", with no list and no mention of locators.

**Second reader.** Confirmed by reading. The corrected doc (sdk_resolver.rs:99-106) still opens by saying the SDK is a workload locator, and sends the reader to the `workloads` module doc, which 'lists them all'. The same file returns `UnsupportedLayout` for ordinary and NuGet SDKs: a relative NuGet folder (line 333), an oddly named entry in `sdk/` (399), a served SDK directory with no regular Sdk.props or Sdk.targets (491), and a NuGet directory that does not exist (508). `resolve_sdk`'s own failure list (from line 195) documents these cases, and the `workloads` list covers only locator declines. The opening sentence is older than the commit, but the commit rewrote this doc, says it is corrected, and added the 'lists them all' claim. The two sibling docs still carry the stale list: diagnostic.rs (`SdkResolutionUnsupported`) names 'a workload set, an install-state pin', and lib.rs:165-169 names 'workload sets, install state'. The `workloads` module doc says sets and install-state manifests are applied, and only uncertified ones decline. The commit did not claim to fix those two, so they are leftovers rather than a broken claim. This is documentation only.

## 4. The new SolutionPath decline is shown to the user as a problem with the on-disk state

R4: tidiness. In `04c07378b`, at `crates/msbuild/src/evaluator.rs:6489`.

**What goes wrong.** A `Directory.Build.props` sets `<SolutionPath>/elsewhere/a.sln</SolutionPath>` in an ordinary SDK project. The walk declines the locator import with `SdkResolutionUnsupported`, and the LSP shows this on the project file: "SDK 'Microsoft.NET.SDK.Workload…' resolution declined — the on-disk state is outside what can be resolved exactly: the workload resolver looks for global.json from the directory of the evaluated SolutionPath, which may be set". Nothing on disk is at fault; the cause is a property value. The message should not blame the disk. The variant's doc also says the resolver declined, but here the resolver is never asked.

**Evidence.** evaluator.rs:6487-6497 pushes `DiagnosticKind::SdkResolutionUnsupported` before calling `resolver`. crates/lsp/src/fsproj_diagnostics.rs:920-924 formats every such diagnostic with "the on-disk state is outside what can be resolved exactly: {reason}", and lines 158-171 keep this kind even when it comes from an imported file. diagnostic.rs:183-191 documents the kind as "the resolver recognised it, but the on-disk state is outside the layout envelope" and "the resolver declines instead".

**Suggested fix.** Drop "the on-disk state is outside what can be resolved exactly" from the LSP's format string, leaving "SDK '{name}' resolution declined: {reason}", as crates/corpus-diff/src/lib.rs:691 already words it.

**Second reader.** The trace is right. With `SolutionPath` set to /elsewhere/a.sln, `read_property` gives a non-empty `Value`, so `locator_may_read_a_solution` returns true and evaluator.rs:6487-6497 pushes `SdkResolutionUnsupported` before the resolver is called. fsproj_diagnostics.rs keeps this kind even when it comes from an imported file, and formats it as 'resolution declined — the on-disk state is outside what can be resolved exactly: {reason}'. So the user is told the disk state is at fault when the cause is a property value. The variant's doc, which says the resolver recognised the SDK and declined over on-disk state, does not describe this site either. Three things make it minor. The decline itself is correct, and the ticket asked for this diagnostic kind. The reason text does name SolutionPath, so the real cause is shown. The LSP's wording is older than the commit and was already wrong for another cause: an existing test covers a decline caused by the MSBuildSDKsPath environment variable, which goes through the same message. The commit adds one more cause the fixed wording misdescribes. The fix belongs in the LSP's format string and the variant's doc, not in the evaluator's check.

## 5. The define-axis docs state a site count and a cause meaning the code doesn't keep

R4: tidiness. In `7571b3023`, at `crates/msbuild/src/lib.rs:921`.

**What goes wrong.** The commit rewrites the doc to say "The flag is raised at exactly three sites" (a define-context diagnostic, the first hidden-content latch, the environment collision). There is a fourth: `into_project` raises the flag and pushes a cause when the project has a rejection. The doc of `define_constants_uncertain` in the same struct still opens "for one of two reasons" and lists neither the collision nor a rejection, though its last paragraph now mentions the collision. The doc of `DefineConstantsUncertaintyCauseKind::Diagnostic` still says the kind is "a diagnostic raised while resolving a user-authored `<DefineConstants>` write or the condition gating it". For `<Project/>` under `DefineConstants=A`, `DEFINECONSTANTS=B` there is no such write and no such diagnostic in `ParsedProject::diagnostics`.

**Evidence.** lib.rs:921-927 ("exactly three sites"); lib.rs:873-874 ("for one of two reasons:"); evaluator.rs:2648-2653, where `if let Some(rejection) = &rejection` sets `define_constants_uncertain = true` and pushes a cause; evaluator.rs:1935-1949, which builds the collision cause directly without calling `push`; diagnostic.rs:627-630.

**Suggested fix.** Drop the count: say that every site which raises the flag pushes its cause at the same moment. Change "for one of two reasons" to a list that includes the collision, and add the collision to the `Diagnostic` kind's doc.

**Second reader.** The commit rewrote the sentence to say 'exactly three sites', but State::into_project also sets define_constants_uncertain = true and pushes a cause when there is a rejection (evaluator.rs:2647-2653). That site is present at 7571b3023 itself (line 2638) and in its parent, so the old count of two was already wrong and the commit restated a wrong count. The field's own doc still says 'for one of two reasons' (lib.rs:873) and lists neither the collision nor a rejection, although its last paragraph now mentions the collision. The doc of DefineConstantsUncertaintyCauseKind::Diagnostic (diagnostic.rs:627-630) still limits the kind to a diagnostic raised while resolving a user-authored write or its gate. The collision cause is built directly in State::new, with no such write and no pushed diagnostic. The invariant the doc draws from the count (flag equals non-empty causes) still holds, so this is a documentation error only.

## 6. Two comments still say the walk takes _MSBUILDTLENABLED for unset

R4: tidiness. In `bf4585ced`, at `crates/msbuild/src/fsc.rs:615`.

**What goes wrong.** The commit corrected the module table in fsc.rs because the walk no longer reads `_MSBUILDTLENABLED` as unset. The doc of `NameDecline::Expansion` in the same file still gives that as the reason for the decline: "MSBuild sets properties the walk takes for unset (`_MSBUILDTLENABLED`, from the command line)". The comment on the `Demo$(_MSBUILDTLENABLED)` case in fsproj_assembly_name_perturbation_diff.rs says the same. For `$(_MSBUILDTLENABLED)` with an empty environment, the walk now pushes `UndefinedProperty` and reads the name as `UnsetInexact(Environment)`.

**Evidence.** fsc.rs:613-617, unchanged by the commit, whose only edit to the file is line 66. fsproj_assembly_name_perturbation_diff.rs:521-522: "A property MSBuild sets from its command line, which the walk takes for unset". evaluator.rs:2106-2109 and property_reads.rs:193-194 make the read inexact.

**Suggested fix.** Give both comments the reason the module table now gives: the build process sets variables in its own environment, and the walk's list of them is not proved complete.

**Second reader.** After the commit, is_build_process_environment_name makes undefined_read_is_exact_but_for_opacity false for _MSBUILDTLENABLED, and both read_property and PropertyReads::read answer UnsetInexact(Environment). So the walk no longer takes the name for unset. The commit removed exactly that phrase from the module table at fsc.rs:66, but the doc of NameDecline::Expansion (fsc.rs:613-616) still says 'MSBuild sets properties the walk takes for unset (_MSBUILDTLENABLED, from the command line)'. The comment at fsproj_assembly_name_perturbation_diff.rs:521-522 says the same. Both are now false descriptions of current behaviour. The decline itself is still right, because the table is not proved complete, so the impact is limited to the comments.

## 7. The table's doc credits the dotnet CLI with names MSBuild's own command line writes

R4: tidiness. In `bf4585ced`, at `crates/msbuild/src/evaluator.rs:5664`.

**What goes wrong.** The doc of `BUILD_PROCESS_ENVIRONMENT_NAMES` says MSBuild's command line writes `_MSBUILDTLENABLED` "and the `dotnet` CLI writes the others (read from an October 2025 dotnet/sdk checkout, not probed)". Two of the others are not the CLI's: `MSBuildLoadMicrosoftTargetsReadOnly` and `MSBUILDLOADALLFILESASWRITEABLE` are written by MSBuild's XMake.cs. The first was also probed (it reads `true`). Someone re-checking the list against dotnet/sdk, as the doc directs, would not find either and could drop them. The new unit test's doc repeats the claim ("and the `dotnet` CLI the others").

**Evidence.** Issue 1060's table: `MSBuildLoadMicrosoftTargetsReadOnly` is set at XMake.cs:916, value `true` (probed); `MSBUILDLOADALLFILESASWRITEABLE` at XMake.cs:1085, only with `-pp`. crates/oracle-harness/src/hostile/env.rs:177-181 already says of the first "MSBuild's command line sets it to true". In the installed SDK 10.0.401, both strings occur in MSBuild.dll and Microsoft.Build.dll, and in neither dotnet.dll nor Microsoft.DotNet.Cli.Utils.dll.

**Suggested fix.** Name the three MSBuild command-line names in the doc and say which were probed, leaving the CLI attribution for the rest. Correct the same phrase in the test's doc at tests.rs:6864.

**Second reader.** The upstream sources confirm it. In the local dotnet/dotnet checkout, MSBuild's XMake.cs sets MSBuildLoadMicrosoftTargetsReadOnly to true (line 646) and MSBUILDLOADALLFILESASWRITEABLE to 1 (line 799). Neither name occurs in the non-test C# of the October 2025 dotnet/sdk checkout that the doc cites as its source. Issue 1060's table also attributes both to XMake.cs and marks the first as probed. In the repo, hostile/env.rs already says 'MSBuild's command line sets it to true'. So the doc's claim that 'the dotnet CLI writes the others (read from an October 2025 dotnet/sdk checkout, not probed)' is false for two names on where they come from, and for one on whether it was probed. The unit test's doc repeats the attribution. Behaviour is unaffected, since the names are declined either way.

