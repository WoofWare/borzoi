# Fix what the review found in `tooling-fcsdump-answers`

Stack `fix-tooling-fcsdump-answers`. Branch: `claude/night/fix-tooling-fcsdump-answers`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/tooling-fcsdump-answers.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/tooling-fcsdump-answers` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/tooling-fcsdump-answers
    git switch -c claude/night/fix-tooling-fcsdump-answers FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of tooling-fcsdump-answers`, so the coordinator knows you have finished.

## 1. No test covers the probe exiting 0, which is the transient failure #1677 is about

R3: a test checks less than it claims. In `bf2bf1e49`, at `crates/sema/tests/all/fcs_dump_unresolved_sdk.rs:461`.

**What goes wrong.** State: FCS's own `dotnet --version` is killed or times out once on a loaded machine, so FCS raises FS3384. The oracle's probe then runs a healthy dotnet, which exits 0. The code refuses this correctly, because only exit 155 with the marker is accepted. No test reaches that branch. If the accept condition were changed to `p.ExitCode = 0 || (p.ExitCode = 155 && reported)`, the oracle would again answer from the last-sorting SDK after a transient failure, and every test in the group would still pass.

**Evidence.** tools/fcs-dump/Program.fs:377 and tools/fcs-dump-legacy/Program.fs:1404 hold `if p.ExitCode = 155 && reported then`. The commit message claims 'Every other end (exit 0, another code, a signal, a timeout, no host) is refused'. READINGS is documented as 'How each way `dotnet --version` can end is read'. Its fake hosts either fail the same way on every run (kill -KILL, kill -PROF, exit 1, exit 155) or run the toolchain's dotnet and succeed on every run. In the second case there is no FS3384, so the probe never runs and the row expects `Answered`. every_mode_refuses_when_dotnet_dies always uses `kill -KILL $$`. a_failed_probe_is_asked_again uses exit 1, exit 1, then 155. No row has FCS's run fail and the probe exit 0. The READINGS comment also says the `exit 1` row stands for a timeout because FCS reports one as exit code 1. The outcome is decided by the oracle's own probe, whose timeout is a separate branch (`not (p.WaitForExit sdkProbeTimeout)`) that the row does not reach.

**Suggested fix.** Add one case, using the run-counter script a_failed_probe_is_asked_again already has: the host exits 1 on its first run and then does `exec "$DOTNET_ROOT/dotnet" "$@"`, in a directory with no pin, expecting RefusedForTheSdk. Reword the READINGS comment so it does not claim the `exit 1` row covers a timeout of the probe.

**Second reader.** I couldn't refute this. At the head, both oracles accept only `p.ExitCode = 155 && reported`, so the code correctly refuses a probe that exits 0. No test reaches that branch. The probe runs only after FCS's own run raised FS3384. In READINGS and every_mode_refuses_when_dotnet_dies each host behaves the same on every run: the failing ones never exit 0, and the succeeding ones raise no FS3384, so the oracle never probes. a_failed_probe_is_asked_again goes exit 1, exit 1, then 155. fcs_dump_sdk_resolution uses only unsatisfiable pins or none, and requires `Accepted` true, so it can't catch over-acceptance. Accepting `ExitCode = 0` as well would therefore pass every row. That is the transient failure #1677 is about, and both the ticket's claim and the commit message name 'exit 0' as refused. The READINGS comment also overstates its cover: FCS reports its own timeout as code 1, but the outcome comes from the oracle's probe, whose timeout is a separate branch. No wrong answer is given today, so this is a test gap and R3 is right.

## 2. The DLL entity comparison's switch to segments is pinned by no test

R3: a test checks less than it claims. In `53b72d51d`, at `crates/sema/tests/all/assembly_entities_diff.rs:89`.

**What goes wrong.** Put the dotted join back in both `pickle_ours` (`r.namespace.join(".")`) and `pickle_theirs` (`e.namespace.join(".")`). Every test stays green. `the_existence_index_is_what_both_readers_report` compares equal dotted strings, and no DLL can hold a quoted-dot segment (FS883, as the message says). The two new pure tests exercise only `pickle_extension_failures` and `common::referenced::entity_disagreement`, not this pair. A decoder that merged `Microsoft`,`FSharp` into one segment for entity rows would then pass this comparison again. The message calls the DLL segment comparison "the gain", and says the tests go red "with the comparisons joined dotted, as before". That does not hold for the `assembly-entities` entity rows.

**Evidence.** assembly_entities_diff.rs `pickle_ours` formats `{:?}` of `r.namespace`, and `pickle_theirs` formats `{:?}` of `e.namespace`. `compare` feeds both to `excess(&ours, &theirs, 20)`. `an_extension_namespace_is_compared_segment_by_segment` calls only `pickle_extension_failures`. `an_entity_namespace_is_compared_segment_by_segment` (common/referenced.rs) calls only `entity_disagreement`, which `assembly_entities_diff::compare` does not use.

**Suggested fix.** Delete `pickle_ours`/`pickle_theirs`' own line format and have `compare` use the `EntityLine` comparison in common/referenced.rs, which the pure test already pins. Otherwise, narrow the message to say the DLL entity comparison has no red test.

**Second reader.** Could not refute. In crates/sema/tests/all/assembly_entities_diff.rs, `pickle_ours` and `pickle_theirs` (lines 80-124) are private and called only from `compare` (lines 303 and 320). `compare` is called only by `the_existence_index_is_what_both_readers_report` and the ignored package-cache sweep, both over real DLLs. Restoring the dotted join on both sides gives equal strings for a correct decoder, and FS883 stops a DLL from holding a quoted-dot segment, so both stay green. The two new pure tests reach only `pickle_extension_failures` and `common/referenced.rs::entity_disagreement`, and `compare` does not use the latter. So the message's 'Red with the comparisons joined dotted, as before' is true of the extension `place` and the `referenced` entity comparison, but not of the DLL entity comparison, which the message also lists as changed and calls the gain. The brief asks for a mutation check on new guards, and this one has none that goes red. Mitigations: the comparison as written is correct and does compare segments today, and the ticket's 'First test' asked only for the two pure tests that exist. Reverting only one side would go red. It is a test gap with an overbroad message, not a wrong comparison.

## 3. The commit message cites suite timings it does not contain, and does not say the ticket's suites were not run

R4: tidiness. In `3288589d4`, at `tools/fcs-dump/Program.fs:7259`.

**What goes wrong.** Someone landing this ticket reads 'suite wall times are below beside the same suites without this change' and takes it that borzoi, borzoi-sema, borzoi-corpus-diff and borzoi-cst ran with the new refusal and that its cost was compared. Nothing below that sentence gives a timing or a suite result. The change adds a refusal and a SHA-256 of every named ref to each file-batch request, and those suites are what would show a caller that reuses a DLL path.

**Evidence.** The message says: 'Cost: not measured in bytes. Each request re-hashes the refs it names ...; suite wall times are below beside the same suites without this change.' The only text after it is 'Ran: cargo fmt; clippy -p borzoi --all-targets; rustdoc -D warnings -p borzoi; fcs_dump_request_lines (5 passed).' The ticket lists the suites as borzoi, borzoi-sema, borzoi-corpus-diff and borzoi-cst. The brief says 'Say plainly if something wasn't run.' The two earlier commits do list what was not run.

**Suggested fix.** Delete the wall-times clause and state that the four suites were not run on this commit, or run them and give the results.

**Second reader.** Confirmed from `git log -1 --format=%B 3288589d4`. The Cost paragraph ends 'suite wall times are below beside the same suites without this change', and the only text after it is 'Ran: cargo fmt; clippy -p borzoi --all-targets; rustdoc -D warnings -p borzoi; fcs_dump_request_lines (5 passed).' It gives no timing and no suite result. The ticket lists the suites as borzoi, borzoi-sema, borzoi-corpus-diff and borzoi-cst, and the brief says to state plainly if something wasn't run; the message doesn't. The two later commits on the branch don't report those full suites either. Only the message is wrong, so R4 is right.

## 4. The commit message says every probe verdict is cached until the child is respawned, but the code caches only one kind

R4: tidiness. In `bf2bf1e49`, at `tools/fcs-dump/Program.fs:391`.

**What goes wrong.** A resident file-batch child is in a directory with an unsatisfiable pin, and dotnet fails twice for a passing reason (FCS's run and the first probe). The message's claim paragraph says the child keeps refusing until it is respawned. The code probes again on the next request, hears exit 155 with the marker, and answers through the fallback. a_failed_probe_is_asked_again asserts exactly that.

**Evidence.** Claim paragraph: 'The verdict is cached per directory for the process's life, as FCS caches its own run's failure, so a transient failure keeps being refused in that child until it is respawned.' Tests paragraph of the same message: 'Only the unsatisfied-pin verdict is cached per directory; a failed probe is asked again (red when every verdict was cached).' The code agrees with the second: sdkPinVerdict stores only `NoInstalledSdkSatisfiesThePin` (`| undetermined -> undetermined` is returned without being stored).

**Suggested fix.** Replace the sentence in the claim paragraph: only the unsatisfied-pin verdict is cached; a transient failure is refused until FCS's caches are cleared when the pin is satisfiable, and is otherwise asked again.

**Second reader.** Confirmed. The claim paragraph of bf2bf1e49 says 'The verdict is cached per directory for the process's life ... so a transient failure keeps being refused in that child until it is respawned.' `sdkPinVerdict` stores only `NoInstalledSdkSatisfiesThePin` and returns `undetermined` without storing it, and a_failed_probe_is_asked_again asserts that a second request in the same child is answered. The Tests paragraph of the same message says so too, so the message contradicts itself. The second half of the sentence is true where the pin is satisfiable (FCS replays its cached failure and the probe never reports 155), but false for the unsatisfiable pin in the scenario, and 'the verdict is cached' is false for every failed probe. The code and its doc comments are right, so only the message needs changing.

## 5. The one-site test's documentation and failure message still name `scriptOptions` as the only way to FCS's resolution

R4: tidiness. In `bf2bf1e49`, at `crates/sema/tests/all/fcs_dump_script_resolution_site.rs:5`.

**What goes wrong.** In the current oracle the single GetProjectOptionsFromScript site is now `scriptResolutionAsReported`, which applies no refusal. A new mode that calls that function directly skips the FS3384 rule and still passes this test, although the test's module doc says one site means the rule 'binds every mode'.

**Evidence.** fcs_dump_script_resolution_site.rs lines 3-9: the oracles reach script resolution 'only through one function each (`scriptOptions`). A rule about which resolutions an oracle may answer from then binds every mode by being written once, there.' Its failure message (line 64) says 'resolve every script through its one `scriptOptions`'. In tools/fcs-dump/Program.fs the call now sits in `scriptResolutionAsReported` (line 442). The rule sits in `scriptOptions` (line 461), which wraps it, and `scriptOptionsBatch` (line 6922) already calls the unwrapped function. The commit did not touch the test file.

**Suggested fix.** Update the module doc: in fcs-dump the one site is `scriptResolutionAsReported`, `scriptOptions` adds the refusal, and only script-options-batch may read the former. Alternatively, have the test also require exactly two uses of `scriptResolutionAsReported` besides its definition.

**Second reader.** The documentation is stale as reported. bf2bf1e49 doesn't touch fcs_dump_script_resolution_site.rs. Its module doc still says each oracle reaches GetProjectOptionsFromScript only through `scriptOptions`, so that a rule 'binds every mode by being written once, there', and its failure message says the same. In fcs-dump the one site is now `scriptResolutionAsReported`, which applies no refusal; `scriptOptions` wraps it with the rule, and `scriptOptionsBatch` already calls the unwrapped function. The legacy oracle still matches the doc. The scenario is weaker than it sounds: a new mode listed in the usage text must be put in RESOLVING or RESOLVES_NO_SCRIPT by fcs_dump_unresolved_sdk's every_mode_is_asked_or_resolves_no_script, and a RESOLVING mode is then asked with a dying dotnet. So a bypass would normally be caught there, or need a false exemption. What is left is a wrong doc and failure message, which is R4. Correcting the text is enough; the extra count check isn't needed.

## 6. Message implies CI does not run the package-cache sweep, but the corpus-diff job gates on it

R4: tidiness. In `53b72d51d`, at `tools/ci/project-corpus-gate.sh:111`.

**What goes wrong.** The commit message says "the package-cache sweep, ignored and not in CI's sweep list, not run". A person landing this would conclude that nothing in CI runs `the_existence_index_is_what_both_readers_report_over_a_package_cache`. In fact CI runs it on every pull request, over about 1,124 assemblies, as the `existence-index` step. It is the widest run of the comparison this commit makes stricter, so the one gate most able to turn red from this change is unrun and is described as not being a gate.

**Evidence.** tools/ci/project-corpus-gate.sh:42 lists `existence-index` in `steps`. Its case at line 111 runs `cargo test -p borzoi-sema --test all assembly_entities_diff::the_existence_index_is_what_both_readers_report_over_a_package_cache -- --ignored`. .github/workflows/ci.yml:1562 runs `bash tools/ci/project-corpus-gate.sh existence-index` in a job commented "Deliberately ungated by `changes`". The sweep is absent only from the other script, corpus-sweeps.sh.

**Suggested fix.** Reword the message to: "the package-cache sweep, which CI's corpus-diff job runs as `project-corpus-gate.sh existence-index`, not run here". Run that step before merging.

**Second reader.** Could not refute. tools/ci/project-corpus-gate.sh:42 lists `existence-index`, and its case at line 111 runs `assembly_entities_diff::the_existence_index_is_what_both_readers_report_over_a_package_cache -- --ignored` with a floor of 1000 assemblies. .github/workflows/ci.yml:1562 runs that step, and AGENTS.md says the corpus-diff job runs on every pull request, ungated. The message's words 'not in CI's sweep list' are literally true only of tools/ci/corpus-sweeps.sh, which has no mention of the existence sweep. A reader would still conclude that CI does not run it, when it is a CI gate over the comparison this commit tightens. Not running it was correct, since the night's brief forbade the corpus gate, and the message does say it was not run. Only the description of its CI status is misleading, so this is a wording fix and not evidence that the gate would fail. Running `project-corpus-gate.sh existence-index` would settle whether it is green.

