# Fix what the review found in `lsp-session-tests`

Stack `fix-lsp-session-tests`. Branch: `claude/night/fix-lsp-session-tests`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-session-tests.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-session-tests-unverified` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-session-tests-unverified
    git switch -c claude/night/fix-lsp-session-tests FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-session-tests`, so the coordinator knows you have finished.

## 1. The `cached_files > 0` check does not show that `env_still_served` replaced the env, though the comment and message say it does

R3: a test checks less than it claims. In `376f2f717`, at `crates/lsp/src/semantic.rs:7273`.

**What goes wrong.** Change `EnvLookup::ResolutionMoved` in `env_still_served` to answer `false` without resolving again. The existing `chosen != key` arm already does this. The fast path then returns `FoldEnv::Gone` and never constructs `Replaced`, which is the state #737 says is untested.

In the replacing generation, `cached_files` was recorded before the fast path ran, so it is still 1. `drop_env` has removed the entry, so the slow path's `confirmed_env` gives `Absent`, and it resolves once and builds once. The counts are (1, 1), the env is new, and nothing is cached. Every assertion in the test passes, although the fast path replaced nothing.

The message says the span check was added on review because "the counts alone are also what the slow path gives". The span check does not separate the two routes either. Today's code does take the `Replaced` route (the author's `Gone` mutation gives (2, 2)), so the gap is in what the assertion proves.

**Evidence.** - Test, lines 7273-7281: "The request found the fold still cached once it was validated, so the fast path's `env_still_served` replaced its env." It asserts only `only_span("semantic.project_lookup").i64_field("cached_files") > 0`.
- `resolved_prefix_and_env_watched`, lines 1800-1805: `cached_files` is recorded straight after `validate_cached_fold`, before `env_still_served` is called.
- `env_still_served`: `if chosen != key { false }`, then `self.drop_env(env)`, then `None => FoldEnv::Gone`.
- `cached_assembly_env`: on `Absent` it makes one `resolve_references` call and one `build_and_cache` call.

**Suggested fix.** Narrow the comment and the message to what is checked: the cached fold's fast path ran. If the stronger claim is wanted, also assert `trace.only_span(ENV_RESOLVED_AGAIN_SPAN)`. With a cached fold, that span opens only when the fast path resolved again, because the slow path would find the entry gone.

**Second reader.** I could not refute this. `cached_files` is recorded in `resolved_prefix_and_env_watched` right after `validate_cached_fold`, before `env_still_served` runs. A positive value therefore shows only that a fold was still cached when the fast path was entered.

From there `env_still_served` can still return `Gone` without resolving, through the `chosen != key` arm or `EnvLookup::Absent`. If `ResolutionMoved` simply answered `false`:
- `drop_env` removes the entry.
- The slow path's `confirmed_env` gives `Absent`, so `keep_if_resolved_alike` is not called.
- `resolve_references` and `build_and_cache` each run once, giving counts (1, 1).
- The env is a new Arc, and the retryable flag keeps both the env and the fold uncached.

Every assertion passes on that route. The comment ("so the fast path's `env_still_served` replaced its env") and the commit message ("so it is the fast path's env_still_served that replaced the env") are therefore not established by the check.

Limits: the behavioural claim (one resolve, one build, nothing cached) is still tested. Today's code does take the `Replaced` route, as the author's (2, 2) mutation shows. The assertion's own text, "the cached fold's fast path ran", is accurate. Also asserting `ENV_RESOLVED_AGAIN_SPAN` would separate the routes, because the slow path finds no entry and never opens that span.

## 2. "The next request resolves again, and caches nothing" checks only the env, not the fold

R3: a test checks less than it claims. In `376f2f717`, at `crates/lsp/src/semantic.rs:7297`.

**What goes wrong.** In `resolved_prefix_and_env_watched`, make the slow-path arm drop the flag: `None => (self.cached_assembly_env(..)?.0, false)`. The `again` generation, which is the only one that takes a transient failure through the slow path, then caches its fold against an env that is not cached.

The test still passes:
- `again` checks only `env_resolutions >= 1` and `!cached_env(&again)`.
- The replacing generation takes its flag from `Replaced`, so it is unaffected.
- The `env_reference_dlls_for_project` precondition reads `cached_assembly_env` directly, so it is unaffected.
- The recovery generation finds no entry for the fold's env, drops the fold and rebuilds.

The assertion text and the commit message ("a further generation resolves again and caches nothing") both claim more than this.

**Evidence.** - Lines 7296-7301: `let (again, counts) = generation(..); assert!(counts.env_resolutions >= 1 && !cached_env(&sema, &again), "the next request resolves again, and caches nothing: {counts:?}")`.
- `cached_env` looks only at `sema.assembly_envs`.
- `cached_resolved_len(&app) == None` is asserted only for the replacing generation, on the line before.

**Suggested fix.** Add `&& sema.cached_resolved_len(&app).is_none()` to that assertion.

**Second reader.** I could not refute this. The `again` generation starts with no cached fold, so it takes the slow path's `None => self.cached_assembly_env(..)` arm and gets its retryable flag there. That flag alone decides whether `resolved_projects` is filled.

The test then checks only `env_resolutions >= 1` and `!cached_env(&again)`, and `cached_env` looks only at `assembly_envs`. If the slow-path arm returned `false` for the flag, the fold would be cached against an env with no entry, and that assertion would still pass.

The later steps would not catch it either. In the recovery generation `env_still_served` finds no key for the fold's env, drops the fold and returns `Gone`, and the slow path resolves, builds and caches normally. The replacing generation takes its flag from `FoldEnv::Replaced`. `env_reference_dlls_for_project` reads `cached_assembly_env` directly.

So "caches nothing", in both the assertion text and the commit message, is checked for the env but not for the fold. Adding `cached_resolved_len(&app).is_none()` closes the gap.

## 3. The stopped-rebuild test can no longer see a refresh owed twice when the request runs again, though its doc still says "once"

R3: a test checks less than it claims. In `154797f1b`, at `crates/lsp/tests/all/dispatch_coalescing.rs:2929`.

**What goes wrong.** Mutation: delete `self.superseded.clear();` from SemanticState::settle_stale_folds (crates/lsp/src/semantic.rs:2441), keeping `self.wants_refresh = true`. Realistic input: a closed B.fs is rewritten on disk with no watch event. A references or semanticTokens request finds the fold stale, and a real didChange to another document stops it mid-rebuild. The didChange's Sync step sends the owed refresh. The rerun then finds the stale fold still in `superseded` and owes a second one, so the client is told to re-pull twice for one change.

Before this commit the test sent `$/borzoi-test/ignored`, which gets a Notify step of its own. That step sent refresh 1, the mutated rerun would owe refresh 2, `session.settle()` would flush it after the ack, and `refreshes == 2` would fail the assertion.

Now `harmless()` is an empty didChange, which gets no step. The debt from the stop and the debt from the rerun land on the same `wants_refresh` bool before anything is sent, so `refreshes == 1` and the mutant passes. The cancellation arm cannot catch it either, because a refused request never rebuilds.

The commit message says the cancellation case "still covers payment by a separate step". It does not mention that payment by a separate step followed by a rerun is now uncovered.

**Evidence.** Read from the code; the mutation was not run.
- semantic.rs:2439-2444: settle_stale_folds clears `superseded` and sets `wants_refresh`.
- semantic.rs:2269-2290: the rebuild takes `self.superseded.remove(&key)` and calls owe_refresh_for_unannounced, which only sets the bool.
- batch.rs `plan`: `Shape::Ignored | Shape::Request { .. } => {}` gives no step, while `Shape::Cancel(_) | Shape::Notification` gives Step::Notify.
- server.rs:2624 maybe_send_refresh: takes the bool and holds later debt until the reply.
- settle_stale_folds has one caller (server.rs:1212), and no other test counts token refreshes after a stop.
- The test's doc: "owes the client a semantic-token refresh, once, wherever it stops after finding it ... and whether it then runs again".

**Suggested fix.** In this test's "run again" arm, send the harmless didChange followed by a notification the server ignores (make StopAtSpan::sends a Vec). The run still stops, and the ignored notification's Notify step pays the refresh before the rerun, as it did before. Otherwise, narrow the doc comment to say that a second refresh owed by the rerun is not checked.

**Second reader.** The trace checks out by reading; the mutation was not run. With `superseded.clear()` deleted, a stop still sets `wants_refresh`. The rerun's parses_for_project_watched (semantic.rs:2269-2290) then removes the retained stale fold and calls owe_refresh_for_unannounced, which finds B's disk text changed and sets the same bool again. An empty didChange is Incoming::Ignored, and plan() gives it no step, so nothing sends between the stop and the end of the rerun's step. Both debts collapse into one refresh and `refreshes == 1` passes. Before the commit, `$/borzoi-test/ignored` got a Notify step that runs before the restarted request. Its finish_step sent refresh 1, the rerun owed refresh 2 behind pending_refresh_id, and session.settle()'s ack released it, so the assertion would have failed. The cancel arm never rebuilds. No other test covers it: settle_stale_folds has one caller, the only other server_requests count (a_request_cancelled_mid_evaluation...) uses only a cancellation, incremental_state_machine records token refreshes as a flag, and observed_counts::refreshes does not stop a request. The commit message admits that payment by a separate step moved to the cancellation case, but not that a separate payment followed by a rerun is now unchecked. The test's doc still claims 'once ... whether it then runs again'. Product code is correct, so this is a test gap only. Running the mutant on this commit and its parent would settle it finally.

## 4. The message says the only other transient restore failure needs a broken TMPDIR, but a restore that times out is transient too

R4: tidiness. In `376f2f717`, at `crates/lsp/src/restore.rs:874`.

**What goes wrong.** Take a restore that runs past the 30 s `RESTORE_DEADLINE`, for example on a loaded machine. `run_bounded` returns `RunResult::Transient`, which becomes `RestoreOutcome::TransientFailure`, with a healthy TMPDIR.

The message's list of what is not covered reads: "the other transient sources, a scratch directory that cannot be made, need a broken TMPDIR and are not exercised". A reader would conclude that the ordinary timeout case is either covered or does not exist. It is neither.

**Evidence.** - `run_bounded`: `BoundedCommand::new(cmd).timeout(RESTORE_DEADLINE).run()`, with `Err(failure) => RunResult::Transient`.
- `ChildFailure` has `Spawn`, `Wedged { after }` and `Stdin`.
- The doc on `RestoreOutcome::TransientFailure`: "Restore did not complete (spawn failure, timeout, wedge)".

**Suggested fix.** Reword the message to say that a restore that times out, and a scratch directory that cannot be made, are also transient and are not exercised.

**Second reader.** I could not refute this. `run_bounded` maps every `Err(ChildFailure)` to `RunResult::Transient`. `ChildFailure` includes `Wedged { after }`, which is the 30 s `RESTORE_DEADLINE` expiring, and `Stdin`, as well as `Spawn`. `restore_to_scratch` turns that into `RestoreOutcome::TransientFailure`, whose doc lists "spawn failure, timeout, wedge".

The commit message says "the other transient sources, a scratch directory that cannot be made, need a broken TMPDIR and are not exercised". That presents the scratch directory as the whole remainder. A timeout needs no broken TMPDIR, and it is neither covered nor named as uncovered.

The test and code are not wrong. The claim's covered input (a dotnet that cannot be spawned) is stated correctly, so this is only an inaccurate statement of what is left out.

## 5. The message points to a suite result that it does not contain

R4: tidiness. In `376f2f717`, at `commit message of 376f2f717, "Run:" paragraph (last line)`.

**What goes wrong.** The "Run:" paragraph ends "cargo test -p borzoi (see below)." Only the trailers follow it. A reader cannot tell whether the crate's suite passed, failed or was never run. The brief requires each commit to give the test groups run and their results, and to say plainly if something was not run.

**Evidence.** - Full message body: "(clean); the test alone (ok); cargo test -p borzoi (see below)." is followed directly by `Co-Authored-By:` and `Claude-Session:`.
- This is the head commit of the branch, so no later commit supplies the result.

**Suggested fix.** Replace "(see below)" with the actual result, or with "not run".

**Second reader.** Confirmed from the commit. The message body ends "the test alone (ok); cargo test -p borzoi (see below)." and only the `Co-Authored-By` and `Claude-Session` trailers follow. This is the head commit, so no later commit gives the result.

The brief asks each commit to state which test groups were run and their results, and to say plainly if something wasn't run. The ticket lists the `borzoi` suite. The message does neither for that suite.

The earlier commits on the branch that I read end with the same dangling "(see below)", so it is a pattern on the branch and not specific to this commit. It is message hygiene only.

## 6. stdio_burst's module doc says no in-memory test runs inbox::forward, but several do

R4: tidiness. In `e318f8464`, at `crates/lsp/tests/all/stdio_burst.rs:2`.

**What goes wrong.** The doc lists three things "which no in-memory test runs": main.rs's transport, the hand-over to the loop's input thread (`borzoi::inbox::forward`), and the exit. The second is false. Every in-memory session started with `server::run` goes through `inbox::forward`, and one test calls it directly. A reader would conclude that this process test is the only cover for `forward`, and could keep it, or drop the others, on that basis. What is really uncovered elsewhere is the stdio transport, `main.rs::serve`'s wiring and the process exit.

**Evidence.** stdio_burst.rs:1-3: "`main.rs`'s transport, the hand-over to the loop's input thread (`borzoi::inbox::forward`) and the exit, which no in-memory test runs." dispatch_coalescing.rs:1887, in `a_burst_behind_a_rendezvous_transport_is_planned_together`: `let inbox = borzoi::inbox::forward(from_client, borzoi::server::INPUT_BUFFER);`. server.rs:729, in `run_with_fetcher`, which `run` calls: `let inbox = crate::inbox::forward(connection.receiver.clone(), INPUT_BUFFER);`. lsp_integration.rs:121 calls `run(server, state)` over `Connection::memory()`; so do workspace_diagnostic_sweep.rs:187, walk_stack_bound.rs:266 and project_deferral_e2e.rs:67.

**Suggested fix.** Remove `inbox::forward` from the list, e.g. "`main.rs`'s stdio transport, its wiring to `server::run`, and the process's exit, which no in-memory test runs."

**Second reader.** I could not refute it. The module doc at stdio_burst.rs:1-3 lists three things and says no in-memory test runs them. That is false for `inbox::forward`. `server::run` calls `run_with_fetcher`, which calls `crate::inbox::forward(connection.receiver.clone(), INPUT_BUFFER)` unconditionally (server.rs:729). lsp_integration.rs's `start_with_caps` calls `run(server, state)` over `Connection::memory()`, so in-memory sessions do go through it. dispatch_coalescing.rs:1887 also calls `borzoi::inbox::forward` directly, over crossbeam channels. The ticket's own notes say the gap is `main.rs::serve`: the stdio transport, its hand-off through `server::run`, and `io_threads.join`. The only charitable reading is that `which` refers to the exit alone or to the three as one chain, but the sentence does not say that. This is a wrong comment only. The test and the product are unaffected. I found no definition of the R labels in the material I read, so I left the label as given.

## 7. The enumerating URI test's doc claims every classifier extension, but the loop takes three of them plus .md

R4: tidiness. In `f6e588574`, at `crates/lsp/src/uri.rs:709`.

**What goes wrong.** The doc says each hostile name is checked "with each extension of `server`'s classifiers", and the commit message calls `.fs, .fsproj, .dll, .md` "the classifier extensions". `classify_change` also dispatches on `.fsi`, `.fsx`, `.props`, `.targets`, `.csproj` and `.cs`, and the loop never passes any of these as the extension. `.md` is not a classifier extension: it falls to the `Ignored` arm. The test therefore covers less than its doc says. No wrong answer follows, because `to_file_path` does not look at the extension.

**Evidence.** uri.rs:708-711: "Every hostile file name ..., and its twin, with each extension of [`server`](crate::server)'s classifiers". uri.rs:724: `for ext in [".fs", ".fsproj", ".dll", ".md"]`. server.rs:651-682, `classify_change`: `Some("fsproj" | "props" | "targets")`, `Some("fs" | "fsi" | "fsx")`, `Some("csproj")`, `Some("dll" | "cs")`, `_ => ChangeClass::Ignored`. The test this was modelled on words it more narrowly: "with each extension a classifier dispatches on a kind of".

**Suggested fix.** Narrow the doc to what the loop does, e.g. "with each of the extensions `.fs`, `.fsproj`, `.dll` and `.md`".

**Second reader.** I could not refute it. The doc at uri.rs:708-710 says `with each extension of [server]'s classifiers`, but the loop at uri.rs:724 takes only `.fs`, `.fsproj`, `.dll` and `.md`. `classify_change` (server.rs:651-682) also dispatches on `props`, `targets`, `fsi`, `fsx`, `csproj` and `cs`, none of which the loop passes. `.md` reaches the `_ => Ignored` arm. The sibling test in server.rs uses the same four extensions but describes them as `each extension a classifier dispatches on a kind of`, meaning one representative per kind; the copied doc lost that qualifier. The ticket's claim never promised every extension, and the commit message lists the four, so the claim itself is met. The effect is an overstated comment only: `to_file_path` is not extension-sensitive and coverage of the claimed property is not reduced. I found no definition of the R labels in the material I read, so I left the label as given.

## 8. Two statements in the new docs contradict the code: another request's cancellation is "published nowhere", and a notification "the loop applies as nothing stops nothing"

R4: tidiness. In `154797f1b`, at `crates/lsp/src/inbox.rs:37`.

**What goes wrong.** 1. `$/cancelRequest` for id "other" while a hover runs. The module doc says a cancellation of a request the run does not answer "is handed over and published nowhere". The code logs its id and moves the shared `cancellations` counter, and the running request's next checkpoint takes the log's lock and scans it.
2. A didChange with `contentChanges: []` while a request runs. The plan document says "a notification the loop applies as nothing stops nothing". The code stops the run for it, and this commit's own tests rely on that.

**Evidence.** - inbox.rs `handover`: `Arrival::Cancels(id) => Some(Handover::Cancel(id))` for every cancellation whose id parses. `perform` then does `log.ids.push_back(id)` and `cancellations.fetch_add(1)`. The sender cannot know which request is running.
- The same module doc's second paragraph says a `$/cancelRequest` puts "its id onto a shared log".
- batch.rs `arrival`: DidChangeTextDocument::METHOD is `Arrival::Stops` by method alone, and its doc says "A text sync whose parameters the loop will not apply still stops a run".
- docs/incremental-lsp-plan.md:4342 has the false sentence; the same document's oracle section describes "a `didChange` with no content change, which stops a run and applies nothing".

**Suggested fix.** In inbox.rs, say that an ignored notification, or a cancellation that does not parse, is published nowhere, and that a cancellation of another request is logged but matches no id the run watches. In the plan, replace the last clause with "a notification whose method the server ignores stops nothing".

**Second reader.** Both sentences are false against the code at head. (1) The inbox.rs module doc lists 'a cancellation of a request the run does not answer' among notifications 'handed over and published nowhere'. But handover() maps every Arrival::Cancels(id) to Handover::Cancel, which pushes the id onto the shared log and moves `cancellations`, a field of the struct named `Published`. The next checkpoint then locks and scans the log. The same doc's second paragraph says a `$/cancelRequest` puts its id onto the shared log, so the doc contradicts itself. The conclusion that it stops no run is right; the stated reason is wrong. (2) The plan's departure note says 'a notification the loop applies as nothing stops nothing'. A didChange with empty contentChanges is Incoming::Ignored, documented as 'applying it does nothing', yet arrival() classes it as Stops by method alone. The same plan's oracle section describes that message as one 'which stops a run and applies nothing', and server.rs's Err(Superseded) comment uses the same 'applies as nothing' phrase for a notification that did stop the run. Documentation only; no behaviour is wrong.

## 9. batch.rs's module docs and two server.rs comments still say any notification that arrives stops the running request

R4: tidiness. In `154797f1b`, at `crates/lsp/src/batch.rs:71`.

**What goes wrong.** A didSave, or a cancellation of an unrelated id, arrives while a hover runs. These comments say the run stops, or that no answer is sent. After this commit the run continues and its answer is sent. One of them (batch.rs:50) is a step in the written argument for why a shared answer is exact, so a reader checking that argument starts from a false premise. The conclusion still holds, because no notification is applied within a step.

**Evidence.** - batch.rs:71-72: "**A request that is running** stops at its next checkpoint when a notification arrives".
- batch.rs:50-51: "no notification is applied within a step (one that arrives stops the run, [`crate::inbox`], and every member with it)".
- server.rs:1172-1174: "The last checkpoint follows the handler, so an answer is sent only if no notification arrived before it was decided".
- server.rs:827-828 (Progress::Stopped): "because a notification arrived while it ran".
- The commit edits both files, but its message lists only the docs of inbox, run_inbox, handle_request and Dispatcher::step as updated, and names only the handlers' wording as left alone.

**Suggested fix.** Say "a notification that stops a run ([`Arrival`])" in these four places. At batch.rs:50, drop the parenthesis's claim and keep "no notification is applied within a step".

**Second reader.** All four passages are still at head and are now too broad. batch.rs:71 says a running request 'stops at its next checkpoint when a notification arrives'. batch.rs:50 says a notification 'that arrives stops the run'. The comment on the last checkpoint in execute says an answer is sent 'only if no notification arrived before it was decided'. Progress::Stopped says it stopped 'because a notification arrived while it ran'; that one is the mildest, since some notification did arrive. After this commit a didSave, or a cancellation of an unrelated id, stops nothing and the answer is sent, as the commit's own new test asserts. The commit edits both files and lists the docs it updated, but these are not among them, and the only wording it says it leaves alone is the handlers'. The repo requires comments to describe the code as it is now. The shared-answer argument's conclusion still holds, because no notification is applied within a step, so this is a stale comment and not a behavioural defect.

