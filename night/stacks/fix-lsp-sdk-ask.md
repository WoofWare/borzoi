# Fix what the review found in `lsp-sdk-ask`

Stack `fix-lsp-sdk-ask`. Branch: `claude/night/fix-lsp-sdk-ask`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-sdk-ask.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-sdk-ask` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-sdk-ask
    git switch -c claude/night/fix-lsp-sdk-ask FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-sdk-ask`, so the coordinator knows you have finished.

## 1. The one-budget test still passes when the fresh helper gets a full 10 s of its own

R3: a test checks less than it claims. In `62d6fff28`, at `crates/lsp/tests/all/sdk_host_resident.rs:399`.

**What goes wrong.** In ResidentHostfxr::ask, change `ask_on_unix(.., left)` to `ask_on_unix(.., SERVER_ASK)`, so the helper gets a second full budget instead of what is left. For the `/sleep` stand-in, the server's CALL_BOUND timer ends the call at 5 s, then the helper waits 10 s. The ask takes about 15 s, half as long again as the 10 s that ASK_STALL_BOUND states. `a_call_that_does_not_return_spends_one_budget_in_all` asserts only `took < 20 s` and counts (1, 1), so it passes. The other two tests do not catch it either. In `a_server_that_does_not_respond_is_abandoned_at_the_deadline` nothing is left, so no helper runs. In `a_call_in_the_server_that_does_not_return_is_ended_by_its_timer` the helper answers at once. So no test holds the claim that the helper is given what is left. The commit's mutation check covers only the no-budget-left guard.

**Evidence.** resident.rs `ask`: `let left = until.saturating_duration_since(Instant::now()); ... ask_on_unix(&self.helper, library, exe_dir, working_dir, left)`. serve.rs:41 `CALL_BOUND = 5 s`; resident.rs:70 `SERVER_ASK = 10 s`. sdk_host_resident.rs:398-402: `took < Duration::from_secs(20)` and `(resident.spawns(), resident.fallbacks()) == (1, 1)`.

**Suggested fix.** Assert `took < CALL_BOUND + SERVER_ASK` (15 s) instead of 20 s. The correct code takes about 10 s, so 5 s of slack for load remains, and the two-budget version fails.

**Second reader.** Could not refute. In the /sleep stand-in the fork's SIGALRM timer (CALL_BOUND, 5 s) ends the call, the server replies with a reason, and `ask` falls to `ask_on_unix(.., left)`. The fresh helper arms no timer of its own (`arm_call_timer` is called only in the server's `answer_here` and `in_fork`), and the call sleeps 90 s, so the helper runs until its run_bounded deadline. The commit's own 35.0 s measurement (5 + 30) confirms that. With SERVER_ASK passed in place of `left`, the ask takes about 15 s, returns Err, and counts (1, 1), so every assertion passes, including `took < 20 s`. No other test catches it. In a_server_that_does_not_respond_is_abandoned_at_the_deadline the budget is already spent. In a_call_in_the_server_that_does_not_return_is_ended_by_its_timer the helper answers at once. The compile-time assertion checks only the constant. The ticket did ask for 'under 20 s, to allow for load', and the test does fail on the old code, but it can pass while the property it names (one budget in all) is false. A bound of CALL_BOUND + SERVER_ASK would separate the two, because the mutant cannot finish in under 15 s.

## 2. Row 4 pins a sidecar launch the LSP never makes, and calls it a known wrong answer

R3: a test checks less than it claims. In `84735618b`, at `crates/lsp/tests/all/csharp_sidecar/sdk_choice.rs:571`.

**What goes wrong.** Row 4's layout: a global.json with sdk.paths ["alt", "$host$"], and a pick in `alt`, which is not the host root R. At this head discovery declines every pick whose root is not R, and the probe fallback declines too. So `dotnet_root_for_project` returns None, `resolve_reference_dlls` returns `declined(NoDotnetRoot)`, and `plan_csharp_builds` is never reached. No sidecar starts and borzoi gives no answer. The row instead starts `alt/dotnet` by hand and asserts `KnownWrong`. The docs call it "the launcher the LSP would start" and the module header says "runs the launcher the LSP would (`plan_csharp_builds`: the picked root's `dotnet`)". The commit says it "pins what we answer today". A reader planning S8 or closing #1622 would conclude that a live wrong answer exists for picks outside R, when that case is already declined.

**Evidence.** sdk_choice.rs:17-18 and 571-573 make the claim, and lines 606-617 pin `KnownWrong`. sdk_discovery.rs `confirm` returns `UnsupportedLayout` ("lies outside the .NET host's install") when `is_the_host_root(root, host)` fails; its module doc says "the cross-check also declines every pick whose root is not R (#1622)". workspace.rs:2177 `probe_dotnet_root` maps `UnsupportedLayout` to `return None`. The test at workspace.rs:9102, `dotnet_root_for_project_names_none_for_a_pick_outside_the_host_root`, documents "so no restore or sidecar build is started for it". semantic.rs:3760-3766 returns `ReferenceSet::declined(ReferencesDeclined::NoDotnetRoot, ..)` when the root is None, before `csharp_project_ref_edges` is called.

**Suggested fix.** Reword row 4, the module header and the commit message. Say that discovery declines this pick, so the LSP starts no sidecar here, and that the row records what `alt/dotnet` would do if it were started. Don't mark it as a wrong answer borzoi gives. Deleting the row also works.

**Second reader.** I could not refute this. In row 4's layout, `alt` is listed first and holds an admitted SDK, so resolution picks in `alt` and calls `confirm`. `is_the_host_root` compares real paths, and `alt` is a real directory in the fixture that is not R, so `confirm` returns `UnsupportedLayout`. The evaluation therefore records no `sdk_install_root`. `probe_dotnet_root` resolves Microsoft.NET.Sdk through the same roots and maps `UnsupportedLayout` to None. Its `roots().first()` fallback, the half of #1622 still open, is reached only on NotFound, VersionNotSatisfied or Roots, not here. `resolve_reference_dlls` then returns `declined(NoDotnetRoot)` before its only call to `csharp_project_ref_edges`, so `plan_csharp_builds` is never reached. The existing test `dotnet_root_for_project_names_none_for_a_pick_outside_the_host_root` pins the same decline. The ticket did ask for this row and for disagreeing rows to be marked wrong. That does not make these statements true: 'alt/dotnet, the launcher the LSP would start', the header's 'launcher the LSP would', and the commit's 'pins what we answer today'. The row measures a hand-started launcher and labels it a known wrong answer of ours. Rows 1 to 3 are unaffected. R3 fits, because the test claims to pin an LSP answer that it does not pin.

## 3. The "steering input" of each wrong row is never checked and names the symptom

R3: a test checks less than it claims. In `84735618b`, at `crates/lsp/tests/all/csharp_sidecar/sdk_choice.rs:389`.

**What goes wrong.** The module doc says each wrong row is "asserted as such, with the input that steered it named". All four `KnownWrong` uses pass the same string, `NOT_THE_RESOLVED_SDK`: "the producer is evaluated with an SDK other than the one hostfxr resolved for the pin". That restates the wrong answer and names no input. The same header then says no row separates which process chose the SDK or by what rule. `pin_row` never reads `steered_by`, and its verdict assertion compares only the literals the row itself passed in. Rows 1 (first run), 2 and 4 never look at `sdk_dirs`. They start the sidecar in `cwd`, under its own empty global.json, so nothing there shows that hostfxr resolved the pin under the sidecar. Any string in `steered_by`, or any set of resolved SDKs in those three runs, would pass.

**Evidence.** Lines 26-28 ("with the input that steered it named") against lines 39-43 ("no row separates"). Lines 385-390 define the constant as "The steering input of every wrong row" while citing only row 1's control. Lines 417-421 assert `verdict == Verdict::Agrees` against `producer_sdk == entry_sdk`, all of them parameters supplied by the caller. The only use of `sdk_dirs` in an assertion is line 504, in row 1's control.

**Suggested fix.** Delete `Verdict` and `NOT_THE_RESOLVED_SDK`: the pinned producer and entry SDK pair already says whether the row agrees. Drop "with the input that steered it named" from the header, and keep the paragraph saying the cause is not separated.

**Second reader.** Every `KnownWrong` passes the same `NOT_THE_RESOLVED_SDK` string, which describes the wrong result (evaluated with an SDK other than the resolved one) and names no input. The module header and the commit's claim both say the steering input is named, and the ticket's done-when requires it. The header's later paragraph and the constant's own doc admit that no row separates the cause, so the file contradicts itself. `pin_row` uses the verdict only in `verdict == Verdict::Agrees`, so any `steered_by` text passes. `sdk_dirs` is asserted only in row 1's control. It is not checked in row 1's first run, row 2 or row 4, although it does appear in failure output. One part of the report is overstated: the Agrees check is not vacuous, because `producer_sdk` and `entry_sdk` are first asserted equal to the observed values. The verdict is therefore redundant with that pair, not unchecked. The main point stands: the test claims to name a cause that it neither identifies nor checks.

## 4. The commit message gives the borzoi suite's result as the unfilled placeholder "RESULTS"

R4: tidiness. In `62d6fff28`, at `commit message of 62d6fff28, line 36 (no file)`.

**What goes wrong.** The message ends its "Ran:" list with `cargo test -p borzoi: RESULTS`. The ticket names borzoi as the suite to run, and the brief asks for the groups run and their results, or a plain statement that something was not run. A reader cannot tell whether the suite passed, failed or was never run.

**Evidence.** `git show -s --format=%B 62d6fff28` line 36: `cargo test -p borzoi: RESULTS`.

**Suggested fix.** Replace the placeholder with the real counts, or say that the full suite was not run.

**Second reader.** Confirmed by `git show -s --format=%B 62d6fff28`: the 'Ran:' list ends `cargo test -p borzoi: RESULTS`. The ticket lists borzoi as its suite, and the brief requires the results or a plain statement that something was not run. The message does record that the sdk_host_ groups and the lib's sdk_host tests pass, so only the full suite's result is missing. The later commits on the branch do not supply it; their messages have the same placeholder.

## 5. The commit message gives the borzoi suite's result as the unfilled placeholder "RESULTS"

R4: tidiness. In `55f659ad1`, at `commit message of 55f659ad1, line 41 (no file)`.

**What goes wrong.** The message ends its "Ran:" list with `cargo test -p borzoi: RESULTS`, so the result of the suite the ticket requires is not recorded.

**Evidence.** `git show -s --format=%B 55f659ad1` line 41: `pass; cargo test -p borzoi: RESULTS`.

**Suggested fix.** Replace the placeholder with the real counts, or say that the full suite was not run.

**Second reader.** Confirmed by `git show -s --format=%B 55f659ad1`: it ends `pass; cargo test -p borzoi: RESULTS`. The ticket's suite is borzoi, and neither a result nor a 'not run' statement is given. The lib's sdk_host tests are recorded as passing; the full suite is not.

## 6. Two module docs still say a fresh helper is asked wherever the server does not answer

R4: tidiness. In `62d6fff28`, at `crates/lsp/src/sdk_host.rs:5`.

**What goes wrong.** A server that never responds spends the whole 10 s budget. `ask` then returns an `Err` and asks no helper, which the updated `a_server_that_does_not_respond_is_abandoned_at_the_deadline` pins with fallbacks == 0. The module docs of sdk_host.rs still say ResidentHostfxr falls back to `ask_hostfxr` "wherever it does not answer". The opening paragraph of resident.rs (line 5) still says it "asks a fresh helper wherever the server does not answer", which contradicts the budget paragraph this commit added to the same docs.

**Evidence.** sdk_host.rs:4-6: `[`ResidentHostfxr`] asks such a server, falling back to `ask_hostfxr` wherever it does not answer`. resident.rs:5: `and asks a fresh helper wherever the server does not answer.` resident.rs:30-33: `Where nothing is left, no helper is asked and there is no answer`. The commit corrected the same sentence in crates/lsp/AGENTS.md but not in these two places.

**Suggested fix.** In both sentences, add "within the ask's one budget", as AGENTS.md now has it.

**Second reader.** Both sentences are at head as quoted: sdk_host.rs:4-6 ('falling back to `ask_hostfxr` wherever it does not answer') and resident.rs:5 ('asks a fresh helper wherever the server does not answer'). `ask` returns an Err without asking a helper when `left.is_zero()`, and a_server_that_does_not_respond_is_abandoned_at_the_deadline pins fallbacks == 0. The commit's diff qualified the same sentence in crates/lsp/AGENTS.md and the later claim paragraphs of resident.rs, but left these two unqualified. The effect is small: resident.rs states the exception further down, and sdk_host.rs points to those docs. Still, both summary sentences are literally false for a server that spends the budget.

## 7. The new docs give the wrong mechanism for MSBUILD_EXE_PATH

R4: tidiness. In `abcf11f00`, at `crates/lsp/src/sdk_discovery.rs:590`.

**What goes wrong.** Set MSBUILD_EXE_PATH=<root>/sdk/10.0.112/MSBuild.dll while the host selects 10.0.401. The field doc says the CLI runs the named MSBuild.dll in place of the selected SDK's, and that the SDKs it serves are in that file's directory. The comment at line 825 says every name resolves against another toolset's directory. In the .NET source, `dotnet msbuild` runs the selected SDK's own MSBuild in process and never reads the variable to choose which one to run. MSBuild's BuildEnvironmentHelper reads it and takes only its tools directory from it. The default resolver serves in-box SDKs from `MSBuildSDKsPath`, which the CLI sets to the selected SDK's `Sdks`. So MSBuildBinPath moves and in-box SDK resolution does not. Declining is still correct and the witness test is sound; only the stated reason is wrong. I read this from the local dotnet source checkout (April 2026) and did not run it against 10.0.401.

**Evidence.** sdk_discovery.rs:590-593: "the .NET CLI runs the `MSBuild.dll` it names in place of the selected SDK's, so the build's toolset (`MSBuildBinPath` and the paths derived from it, the SDKs it serves) is that file's directory". The same claim is at sdk_discovery.rs:824-826 and sdk_discovery/tests.rs:2257. Against it, MSBuildForwardingAppWithoutLogging.cs: `GetMSBuildExePath()` returns `Path.Combine(AppContext.BaseDirectory, "MSBuild.dll")`, `ExecuteInProc` calls `MSBuildApp.Main`, and `GetMSBuildRequiredEnvironmentVariables` sets `MSBuildSDKsPath` to `AppContext.BaseDirectory/Sdks` when it is unset. BuildEnvironmentHelper.cs:129 reads MSBUILD_EXE_PATH, and its `MSBuildSDKsPath` property returns the environment variable first. DefaultSdkResolver.cs:33 resolves from that property.

**Suggested fix.** Narrow the three comments to what was observed: MSBuild takes `MSBuildBinPath`, and the paths derived from it, from the directory of the file the variable names, so the seeds discovery would give are wrong. Drop "the CLI runs", "the SDKs it serves" and "every name resolves against another toolset's directory".

**Second reader.** Could not refute from source. In the local dotnet checkout (10.0.2xx, April 2026), MSBuildForwardingAppWithoutLogging.GetMSBuildExePath returns AppContext.BaseDirectory/MSBuild.dll, and by default Execute calls MSBuildApp.Main in process. The CLI reads MSBUILD_EXE_PATH only in ProjectFactory and ProjectToolsCommandResolver (project-tool command resolution), not to choose what `dotnet msbuild` runs. BuildEnvironmentHelper.TryFromEnvironmentVariable reads it, which is what moves MSBuildBinPath. The CLI also sets MSBuildSDKsPath to the selected SDK's Sdks when it is unset, and DefaultSdkResolver resolves from that variable first, so in-box SDKs still come from the selected SDK. So 'the .NET CLI runs the MSBuild.dll it names in place of the selected SDK's' (sdk_discovery.rs:590, tests.rs:2257), 'the SDKs it serves' and 'every name resolves against another toolset's directory' (line 824) are wrong as stated. One qualification for the fix: SdkResolverLoader loads the resolver manifests from the redirected tools directory's SdkResolvers, so workload and NuGet resolution may be affected; the comments should not claim that nothing about resolution moves. Behaviour (a decline) and the MSBuildBinPath witness are correct. I did not run 10.0.401. To settle it there, run `dotnet msbuild` with the variable set on a Microsoft.NET.Sdk project and read `-getProperty:MSBuildSDKsPath`, and the imported Sdk.props path from `-pp`.

## 8. GENERATION_EVENT's documented field list omits the two new fields

R4: tidiness. In `86c8aff2f`, at `crates/lsp/src/observed.rs:40`.

**What goes wrong.** The doc on `GENERATION_EVENT` lists the event's fields group by group and ends "and its [`Generation::folds`] (`folded`)". The event now also carries `hostfxr_asks` and `hostfxr_in_server`, which `edit_counts` requires (it panics if a listed field is missing). A reader using this doc as the event's schema would not learn that they exist. `State::end_generation`'s doc ("logging what its source reads ... and its folds cost") was left stale in the same way.

**Evidence.** observed.rs:40-48 stops at `folded`. The `tracing::debug!(name: GENERATION_EVENT, ...)` call in vfs.rs emits `hostfxr_asks = hostfxr.asks, hostfxr_in_server = hostfxr.answered_in_server`. server.rs:268-270 lists reads, evaluations, ownership walks, parses, envs and folds only, although the function now passes `counts.hostfxr`.

**Suggested fix.** Add "and its [`Generation::hostfxr`] (`hostfxr_asks`, `hostfxr_in_server`)" to the list in observed.rs, and mention the hostfxr asks in server.rs's sentence.

**Second reader.** The doc on `GENERATION_EVENT` lists the event's fields exhaustively and ends at `folded`. The `tracing::debug!` call in vfs.rs now also emits `hostfxr_asks` and `hostfxr_in_server`. At the base commit 6d7b573a1 the list matched the emitted fields, so 86c8aff2f made it stale. That commit edited observed.rs and updated the doc on `Vfs::end_generation_with`, but not this list. The doc on `State::end_generation` in server.rs also omits the hostfxr asks, although the function now passes `counts.hostfxr`. This is documentation only, so R4 is right.

## 9. Both commit messages report the full suite's result as the unfilled placeholder "RESULTS"

R4: tidiness. In `84735618b`, at `commit message of 84735618b, line 71 (and of 86c8aff2f, line 42)`.

**What goes wrong.** Under "Ran:", both messages end "cargo test -p borzoi: RESULTS". The placeholder was never replaced, so the messages list the crate's suite as run without saying whether it passed. The brief asks for the test groups run and their results, or a plain statement that something wasn't run. A maintainer landing these can't tell whether the suite passed on either commit.

**Evidence.** `git log -1 --format=%B 84735618b` line 71: "alone; cargo test -p borzoi: RESULTS". `git log -1 --format=%B 86c8aff2f` line 42: "sdk_host_crosscheck: pass; cargo test -p borzoi: RESULTS". The stack's first commit, abcf11f00, has the line filled in: "cargo test -p borzoi: pass (lib 1085, integration 724, 27 ignored)".

**Suggested fix.** Replace the placeholder in each message with the actual result, or with "not run".

**Second reader.** Confirmed from the commit messages: line 71 of 84735618b and line 42 of 86c8aff2f both read 'cargo test -p borzoi: RESULTS'. The brief requires the test groups run and their results, or a plain statement that something was not run. Neither message says elsewhere whether the full suite passed. The report understates the extent: 62d6fff28 (line 36) and 55f659ad1 (line 41) carry the same unfilled placeholder, so four of the five commits need fixing. Only abcf11f00 has the result filled in.

