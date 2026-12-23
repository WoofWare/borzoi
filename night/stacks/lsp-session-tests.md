# Sessions that aren't stopped for nothing, and the tests that watch them

Stack `lsp-session-tests`. Branch: `claude/night/lsp-session-tests`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** #1154, #841 and #745 are one rule about installing a tracing subscriber in a test, and as written #745 contradicts #1154, so they have to be settled together. #1154, #743 and #713 all edit incremental_state_machine.rs. #722, #1286 and #737 are small tests that share no function with other work.

**Watch out for:**

- In flight, #1770: its branch adds event capture to test_trace.rs (CapturedTrace, CaptureSubscriber). It doesn't change capture itself, so keep the edit there to that function.
- In flight, #1768, and verdict-lookups stage 7: both add entries to crates/lsp/clippy.toml, and the second also edits the list of bans in observed.rs. Append, and expect a small merge.
- sema-env-gaps, stage 14: changes the projects incremental_state_machine generates. The pinned scripts and StopAt are separate.
- lsp-confirmed-values, stage 12: changes what server.rs::handle_other_notification does after a watch event. #743 must keep didChangeWatchedFiles a notification that stops a run.
- Tickets #1262, #1119 and #1360 in other stacks also lower PENDING_BACKLOG in coverage.rs.

## 1. One test session no longer waits for another's subscriber to end

Issue: [1154](https://github.com/WoofWare/borzoi/issues/1154). Size S. Value: test gap.

**Claim.** In the lsp integration-test binary, a session that installs a tracing subscriber answers its first request without waiting for any other subscriber scope to end, and each scope still sees every event of its own thread. Covers all callers of common::with_subscriber.

**First test.** In crates/lsp/tests/all/common/mod.rs or a group beside it, pure Rust: thread A enters with_subscriber and waits on a channel; thread B enters with_subscriber and sends from inside its closure. B's message must arrive while A is still inside, with borzoi_spawn::default_timeout() as the hang guard. Today B blocks on the lock A holds and the wait gives up. Then the session form, in incremental_state_machine.rs: inside with_subscriber on the test thread, start Client::start_with(tmp, Mode::Pull, Instrument::Hooks(HookHandle::default())), call settle() and drop the client; today the barrier fails (BORZOI_CHILD_TIMEOUT_SECS=3 shows it quickly).

**Files.** `crates/lsp/tests/all/common/mod.rs`, `crates/lsp/tests/all/incremental_state_machine.rs`, `docs/incremental-lsp-plan.md`

**Suites.** borzoi

**Note.** It is first because the next ticket reuses the helper, and because this flake fails other people's gates. Hold the lock only while the abstaining global subscriber is installed, the new one is registered and the interest cache is rebuilt. I read tracing-core 0.1.36 and it supports this: interest is recomputed on registering a dispatcher, registering a callsite or an explicit rebuild, not on dropping one, and with the global subscriber registered no result is `never`. Prove it with a test of several overlapping scopes on different threads, each hitting fresh callsites and asserting that it saw all its own events. If that test fails, put the lock back, skip this ticket, and keep the whole-scope lock in the next one.

**What the first reader found on 1154.** PR 1692 only made the wait read the run's child bound. A session with a subscriber still holds with_subscriber's process-wide lock for its whole script, so the next such session's first barrier still waits out that script on the hang guard's clock, which is what the issue says must stop. Root cause: crates/lsp/tests/all/common/mod.rs::with_subscriber holds the SUBSCRIBERS mutex across the caller's closure, when only installing the subscriber and rebuilding the interest cache need it. Why I think the lock can be released before f() runs: once the global Abstain subscriber is registered it takes part in every recomputation, so no interest computed from the dispatcher list is `never` and the maximum level is always TRACE. In tracing-core 0.1.36 I saw recomputation only on registering a dispatcher, registering a callsite, or an explicit rebuild, not on dropping one. That is from reading the source, so check it: add a test with several overlapping scopes on different threads, each hitting fresh callsites, asserting that each sees all its own events. Keep the lock around the Abstain install, with_default's registration and the rebuild. If it does not hold up, the fallback is for Client::start_with to wait, off the hang guard's clock, until its server thread has entered its scope; that needs its own bound, since a wedged session leaves its thread detached still holding the lock. Update the comments on with_subscriber and hang_guard, and the paragraph in docs/incremental-lsp-plan.md near line 4147. Expect the suite to use more CPU at once, as these sessions will now overlap. The other fixed bounds listed in the issue are out of this change.
- crates/lsp/tests/all/common/mod.rs:56: let _alone = SUBSCRIBERS.lock(), held while f() runs
- crates/lsp/tests/all/incremental_state_machine.rs:1766: crate::common::with_subscriber(subscriber, || { run_inbox(...) }), the whole server loop under the lock
- crates/lsp/tests/all/incremental_state_machine.rs:1404: 'which every such session in this binary holds for its whole script, so that answer waits out the sessions ahead of it'
- commit 71443cb6d (#1692): waits give up at the run's child bound
- tracing-core 0.1.36 src/callsite.rs: register_dispatch rebuilds every callsite's interest and the maximum level under the dispatcher list's write lock

## 2. Every test subscriber goes through one helper, and clippy refuses the rest

Issues: [841](https://github.com/WoofWare/borzoi/issues/841), [745](https://github.com/WoofWare/borzoi/issues/745). Size S. Value: test gap.

**Claim.** Within the borzoi lib test binary, test_trace::capture records every span its closure opens on the capturing thread, whichever thread first reached the span's callsite and whatever other captures are live. In both of the crate's test binaries every scoped subscriber is installed by the same helper, which puts the abstaining global subscriber in place first. In crates/lsp, installing a subscriber through tracing::subscriber::{with_default, set_default, set_global_default}, or the tracing::dispatcher functions of the same names, is refused by clippy except at sites carrying an #[expect] with a reason.

**First test.** A new tests module in crates/lsp/src/test_trace.rs. Define fn probe() { let _s = tracing::info_span!("test_trace.probe").entered(); }, used by nothing else, then run capture(|| { std::thread::spawn(probe).join().unwrap(); probe(); }) and assert exactly one "test_trace.probe" span. Run alone it should give 0 spans today and 1 after the fix (from tracing-core's source, not run). Second test, beside clippy_config_bans_reading_the_evaluators_own_verdicts in observed.rs: the tracing paths are listed in clippy.toml, which today has none.

**Files.** `crates/lsp/src/test_trace.rs`, `crates/lsp/clippy.toml`, `crates/lsp/src/observed.rs`, `crates/lsp/tests/all/common/mod.rs`, `crates/lsp/examples/edit_counts.rs`

**Suites.** borzoi

**Note.** One root cause: capture calls with_default directly, with no global subscriber in place. #745's own suggested test (a second capture must wait for the first to finish) contradicts #1154, so don't write it; the lock covers installation only. If #1154 was skipped, the lock covers the whole scope, and then that test is the right one. Observe the first test failing by running it with the filter, since a second live capture hides the bug. The lib's unit tests can't see tests/all/common, so share the helper as one file both include with #[path]; each binary needs its own static either way. Check once that cargo clippy --all-targets rejects a direct install and gives no unresolved-path warning. Leave telemetry.rs alone; edit_counts.rs needs the #[expect].

**What the first reader found on 841.** The test's capture still installs a scoped tracing subscriber with nothing protecting tracing's process-wide callsite cache. With at most one dispatcher registered, tracing-core computes a new callsite's interest from the calling thread's own default, so another test thread that reaches find_references first, with no subscriber, stores `never` and the capturing thread then loses that span. That matches the missing parent span in the issue. Root cause: crates/lsp/src/test_trace.rs::capture installs a scoped subscriber without first installing a global subscriber that answers every callsite `sometimes`, so a callsite first registered by a thread with no subscriber is cached as `never` for the whole process. Fix: install the Abstain subscriber once through set_global_default before the first capture, and call tracing::callsite::rebuild_interest_cache() inside the scope, as common::with_subscriber does. telemetry::init is the only other global install in the crate and only main.rs calls it. The issue's second sighting, 'a stray span in the capture', is not explained by this: the subscriber is thread-local, so another thread's spans cannot enter it; I think it is the same missing span described differently. Issue 745 asks for the shared rule to be enforced. If one agent takes both, put the helper in one module compiled under the crate's existing test-support feature, use it from both test binaries, and ban tracing::subscriber::with_default elsewhere in crates/lsp/clippy.toml.
- crates/lsp/src/test_trace.rs:151: tracing::subscriber::with_default(subscriber.clone(), f), with no lock and no global subscriber
- tracing-core 0.1.36 src/callsite.rs, Rebuilder::JustOne => dispatcher::get_default(f), used by DefaultCallsite::register
- tracing-core 0.1.36 src/subscriber.rs:676: NoSubscriber::register_callsite returns Interest::never()
- crates/lsp/tests/all/common/mod.rs:50: with_subscriber documents this failure and installs a global Abstain; the lib's capture does not use it
- crates/sema/src/fold_counts.rs:163: the sema test installs the same kind of Abstain for the same reason

**What the first reader found on 745.** common::with_subscriber holds the lock for the integration-test binary, but only by convention: nothing stops a direct install. The library's own unit-test binary doesn't follow it at all. test_trace::capture installs a scoped subscriber with no lock and no global Abstain, and tests in server.rs, semantic.rs and references.rs use it in parallel. Root cause: crates/lsp/src/test_trace.rs::capture calls with_default directly, so two unit tests' registrations and drops can race on tracing's process-wide callsite interest. crates/lsp/clippy.toml has no ban that would have caught it. The library's unit tests can't see tests/all/common, so share the helper (lock, Abstain, rebuild_interest_cache) as one file that both include by #[path], or keep two copies: each binary needs its own static either way. capture must not nest, since a std Mutex would deadlock; no nested use was seen. The non-test site to mark is examples/edit_counts.rs:2135, a process of its own. telemetry.rs:135 installs through tracing_subscriber's `.init()` under the otel feature, which these paths don't cover; leave it alone. Clippy resolves the defining path, so confirm that the tracing::dispatcher entries match (that module re-exports tracing_core::dispatcher) and that clippy gives no unresolved-path warning. crates/sema/src/fold_counts.rs has one scoped install of its own, in another crate and outside this issue. The in-flight 1768 also edits crates/lsp/clippy.toml, so expect a small merge.
- crates/lsp/src/test_trace.rs:151 let result = tracing::subscriber::with_default(subscriber.clone(), f);
- crates/lsp/tests/all/common/mod.rs:54 static SUBSCRIBERS: std::sync::Mutex<()>
- crates/lsp/tests/all/common/mod.rs:61 tracing::subscriber::with_default(subscriber, || {
- crates/lsp/src/server.rs:2759 let (result, trace) = crate::test_trace::capture(|| {
- crates/lsp/src/semantic.rs:10566 let ((p2, _), trace) = crate::test_trace::capture(|| {
- crates/lsp/clippy.toml: disallowed-methods has no tracing entry

## 3. A notification the server ignores doesn't stop a running request

Issue: [743](https://github.com/WoofWare/borzoi/issues/743). Size M. Value: performance.

**Claim.** A running request is not stopped by a notification whose method the server ignores (anything but didOpen, didChange, didClose, didChangeWatchedFiles, $/cancelRequest and exit), nor by a $/cancelRequest that names neither the running request nor one sharing its run. Every other notification stops it as today.

**First test.** In dispatch_coalescing, modelled on a_request_cancelled_while_its_shared_run_runs_is_refused_alone: open A and C, admit a hover on C, and send `$/cancelRequest` for the unused id "other" through the inbox at the hover's first checkpoint. Today session.stops is 1 and the hover runs twice; it should be 0 stops and one run, with the same answer. Repeat with textDocument/didSave of A. There is no reference tool: the expected values follow from those notifications changing no state.

**Files.** `crates/lsp/src/inbox.rs`, `crates/lsp/src/inbox/tests.rs`, `crates/lsp/src/server.rs`, `crates/lsp/tests/all/dispatch_coalescing.rs`, `crates/lsp/tests/all/incremental_state_machine.rs`, `docs/incremental-lsp-plan.md`

**Suites.** borzoi

**Note.** Keep the order the inbox proves: into the channel first, then published. A run must watch its own id and those of its Step::Share members, for example through a log of cancelled ids read only when a counter moves. Extend the exhaustive interleaving test in inbox/tests.rs with an ignored notification, a cancel of the running request and a cancel of another. Existing tests force stops with the ignored method `$/borzoi-test/ignored` (dispatch_coalescing.rs `ignored()`, incremental_state_machine.rs StopAt); switch them to something harmless that still counts, such as a didChange with empty contentChanges, or they test nothing. Leave out the issue's second point, the extra refresh from settle_stale_folds.

**What the first reader found on 743.** inbox::handover counts every notification and Watch::check stops the running request on any count change. So a didSave, an unknown method, or a $/cancelRequest for some other request stops the run and makes it start again. The module documentation states this as a known cost. Root cause: crates/lsp/src/inbox.rs::handover counts by message kind alone, and Watch holds only a count, so a checkpoint cannot tell a notification that does nothing to this run from one that does. Keep the order the inbox proves: into the channel first, then published. A cancellation needs its id shared with the running request (for example a log of cancelled ids that is read only when a counter moves), and the run must watch its own id and those of its Step::Share members. Extend the exhaustive interleaving test in inbox/tests.rs with an ignored notification, a cancel of the running request and a cancel of another. Existing tests use the ignored method `$/borzoi-test/ignored` to force stops (dispatch_coalescing.rs `ignored()`, incremental_state_machine.rs StopAt). Switch them to something harmless that still counts, such as a didChange with empty contentChanges, or they become vacuous. A cancel of a workspace/diagnostic sweep in flight would then wait for the running request to finish. Leave out the issue's second point, the one extra refresh from settle_stale_folds: its doc comment accepts it, because deciding exactly would read every Compile item before handling the notification. The first test group sets dotnet_root to a missing directory, so it needs no SDK.
- crates/lsp/src/inbox.rs handover(): `let notification = matches!(message, Message::Notification(_));` then `actions.push(Handover::Count)`
- crates/lsp/src/inbox.rs module docs: `a cancellation of another request, or a notification the server ignores, stops a running request too`
- crates/lsp/src/inbox.rs Watch::check: `counter.load(Ordering::Acquire) != self.seen => Err(Superseded)`
- crates/lsp/src/server.rs:1913 handle_other_notification returns at once unless the method is didChangeWatchedFiles
- docs/incremental-lsp-plan.md Stage 9 open gaps: `A notification that cannot change what a request read (a cancellation of another request, didSave) stops it all the same`

## 4. The real binary is held to a burst on stdin

Issue: [722](https://github.com/WoofWare/borzoi/issues/722). Size S. Value: test gap.

**Claim.** Test only. For a burst written in one go to the real borzoi binary's stdin (initialize, initialized, didOpen, then hover/didChange pairs on one buffer, a last hover, shutdown, exit), stdout is nothing but well-formed LSP frames, every request id is answered exactly once, no hover answer describes a text other than the one that was current when the hover was sent, and the process exits 0. The number of coalesced requests is not asserted.

**First test.** New group crates/lsp/tests/all/stdio_burst.rs. Spawn env!("CARGO_BIN_EXE_borzoi") through borzoi_spawn::BoundedCommand with stdin_bytes holding the whole burst, on inmemory:///Sample.fs so no project or SDK is consulted. The text cycles through `let x = 1`, `let x = "s"`, `let x = 1.0`, with one hover on x after each. Each hover id appears once, holding either ContentModified (-32801) or the type of the version it was sent against; the last holds the last version's type, and shutdown answers null. It should pass today, so show it can fail: drop the ContentModified refusal in batch.rs::plan, and separately add a println! in serve.

**Files.** `crates/lsp/tests/all/stdio_burst.rs`, `crates/lsp/tests/all/main.rs`

**Suites.** borzoi

**Note.** Set BORZOI_LSP_CACHE_DIR to the empty string and point DOTNET_ROOT at an empty directory to keep the child hermetic. Advertise pull diagnostics, or ignore the server's own notifications and requests when collecting responses. About 64 pairs is enough. Assert nothing about time.

**What the first reader found on 722.** The burst is only tested in memory: a_burst_behind_a_rendezvous_transport_is_planned_together drives run_inbox over crossbeam channels. No test under crates/lsp/tests spawns the borzoi binary as a language server; CARGO_BIN_EXE_borzoi is used only to name the hostfxr helper. The buffer has since been renamed from server::buffer_input to inbox::forward, but the gap is as filed. Root cause: No product defect is known. crates/lsp/src/main.rs::serve (stdio transport, the server::run hand-off to inbox::forward, and io_threads.join) has no test that runs it, so a stray write to stdout, a lost wire-up of the input thread, or a hang at exit would pass every suite. BoundedCommand writes stdin from its own thread and drains both pipes, so a large burst cannot deadlock, and its timeout covers a hang. Set BORZOI_LSP_CACHE_DIR to the empty string (disables the assembly cache) and point DOTNET_ROOT at an empty directory to keep the child hermetic. Advertise pull diagnostics, or simply ignore server notifications and requests when collecting responses. Make the burst well over INPUT_BUFFER-independent sizes (say 64 pairs) but do not assert on timing. The other LSP cache streams in flight do not touch this file.
- crates/lsp/tests/all/dispatch_coalescing.rs:1881 fn a_burst_behind_a_rendezvous_transport_is_planned_together() (crossbeam channels, not a process)
- crates/lsp/tests/all/common/hostfxr.rs:24 Path::new(env!("CARGO_BIN_EXE_borzoi")) (helper only)
- crates/lsp/src/main.rs:43 let (connection, io_threads) = Connection::stdio();
- crates/lsp/src/inbox.rs:110 `lsp-server`'s stdio transport hands each message over a rendezvous channel
- crates/lsp/src/batch.rs:28 text sync changes is answered `ContentModified` without running

## 5. A lost token refresh on edit or close fails a pinned script

Issue: [713](https://github.com/WoofWare/borzoi/issues/713). Size S. Value: test gap.

**Claim.** If didChange or didClose of an F# source owes no semantic-token refresh, a pinned script of incremental_state_machine fails. The set is those two notifications with no watch event pending. No product code changes.

**First test.** In incremental_state_machine::pinned_scripts, push mode: P compiles A then B; on disk A is `let x = 0` and B is `let y = A.x`. Commands: Open A, Open B, Edit A to empty, Close A. It passes on today's code, so show it can fail with a temporary change: make State::note_source_sync owe nothing for didClose (M4). The client should then keep B's tokens with A.x unbound while a fresh session binds it. Also check M7 (no text sync owes a refresh) against the existing script `an edit refreshes the tokens of the files after it`. Both outcomes are inferred from reading.

**Files.** `crates/lsp/tests/all/incremental_state_machine.rs`, `docs/incremental-lsp-plan.md`

**Suites.** borzoi

**Note.** Run the two mutations before writing anything. If both are already caught, only the plan document needs correcting: do that and say so. If M7 still passes every pinned script, the ticket's reading is wrong; look at the token re-pull in Client::sync_views. Restore the mutations from a copy, not with git checkout. The harness copies the devshell's hostfxr and launcher.

**What the first reader found on 713.** The masking the issue describes looks gone by reading. check() compares what the client shows before its direct queries whenever no watch event is pending, and since commit f1c4cb17f, made after the M4/M7 plants were recorded, a fold that finds a buffer's own edit owes no refresh. What is left is small: no pinned script covers a didClose that owes no refresh, and the plan document still describes the old blind spot. Root cause: crates/lsp/tests/all/incremental_state_machine.rs::pinned_scripts has no script in which closing an edited buffer changes the tokens of another open buffer. The generated runs are 16 cases at a fixed seed and may not draw one. Run the two plants before writing anything. If M7 still passes every pinned script, my reading is wrong and the masking is real: look at the token re-pull in Client::sync_views. If both plants are already caught, correct the plan document and close the issue. With watch events pending, check() must still query first, as its doc comment explains; leave that. The harness needs the devshell: write_initial_disk copies its hostfxr and launcher, and some pinned scripts use the reference-pack DLLs. Restore the plants from a copy, not with git checkout.
- crates/lsp/tests/all/incremental_state_machine.rs:2839 check(): `if !unflushed { compare_displayed(...) }` runs before the direct queries
- crates/lsp/src/semantic.rs:2408 owe_refresh_for_unannounced: a move to an open buffer's text owes nothing
- commit f1c4cb17f (06:45) `lsp: a change owes one semantic-token refresh` follows ddf16efe6 (06:29), which recorded the M4 and M7 plants
- crates/lsp/tests/all/incremental_state_machine.rs pinned_scripts: `an edit refreshes the tokens of the files after it` should now catch M7
- crates/lsp/tests/all/incremental_state_machine.rs:3889 the only pinned Cmd::Close script, whose other open buffer (`A`) is empty, so it shows no tokens to go stale
- docs/incremental-lsp-plan.md, end of Stage 7: `M4 and M7 show a blind spot of incremental_state_machine`

## 6. File URIs are tested with every hostile file name

Issue: [1286](https://github.com/WoofWare/borzoi/issues/1286). Size S. Value: test gap.

**Claim.** For every name in hostile::name's alphabet (and its twin), spelt in a file: URI with every byte escaped and with only the bytes RFC 3986 needs escaped, as the last segment and as a directory followed by '..' and another name, UriExt::to_file_path gives exactly the path of the decoded segments, or refuses where the property already says it must. A census shows that every name dimension reached the check.

**First test.** In crates/lsp/src/uri.rs's tests: a new enumerating test that opens coverage::open(file!(), "client_file_uri_names", &[]), checks each rendered name in both spellings and both positions with the existing property's body, and calls census.finish. It fails today because boundaries.tsv declares no such census for uri.rs (the row is 'pending 3'). No wrong answer is known: to_file_path is expected to pass. The reference is the url crate's parse plus the decoded-segment rule already in the property.

**Files.** `crates/lsp/src/uri.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/oracle-harness/src/hostile/coverage.rs`, `crates/lsp/tests/manifests/hostile/client_file_uri_names.txt`

**Suites.** borzoi, borzoi-oracle-harness

**Note.** Move the property's body into a function so the enumeration and the proptest check the same thing. Mix names into the proptest once per case at hostile::RATE, not once per segment; the RATE doc says why. server.rs's test module has the census pattern to follow and a percent-encoding helper, `spelt`. Lower PENDING_BACKLOG's level 3 by one. Other stacks edit that line too, so expect a one-line conflict.

**What the first reader found on 1286.** uri.rs is still pending at level 3, and its segment generator draws dot segments, escapes and a few literals but no hostile file name. The property and the hostile name library both exist, and server.rs already has a census over the same names in URIs to copy. Root cause: crates/lsp/src/uri.rs::tests::uri_segment builds segments from its own small alphabet and never samples borzoi_oracle_harness::hostile::name, so the file's boundaries row is pending. Pull the property's body out into a function, so the enumeration and the proptest check the same thing. Mix names into the proptest once per case at hostile::RATE (hostile::mixes, then Alphabet::pick), not once per segment: the RATE doc comment explains why, and getting this wrong sank the first attempt. A percent-encoding helper named `spelt` exists in server.rs's test module; share it or copy it. Keep the unix gating the property has. Lower PENDING_BACKLOG level 3 from 235 to 234 in coverage.rs. Every other retrofit edits that same line, so expect a trivial conflict if several run on separate branches. Generate the manifest with BORZOI_UPDATE_MANIFESTS=1. The other proptests in uri.rs share uri_segment but are not named by the issue; leave them. #1119 is the umbrella for all pending rows, not a duplicate.
- crates/oracle-harness/src/hostile/boundaries.tsv:155 'crates/lsp/src/uri.rs pending 3'
- crates/lsp/src/uri.rs:623 'The file's row in the hostile library's table is `pending 3`: drawing `hostile::name` here belongs to the library's level-3 retrofit (#1286)'
- crates/lsp/src/uri.rs:765 'fn client_file_uri_denotes_one_component_per_segment(' draws only uri_segment()
- crates/lsp/src/server.rs:3945 'let census = coverage::open(file!(), "uri_classifier_names", &[]);' (the pattern to follow)

## 7. A transient failure while an env is replaced caches nothing

Issue: [737](https://github.com/WoofWare/borzoi/issues/737). Size S. Value: test gap.

**Claim.** When a cached fold's env no longer resolves alike and the re-resolution fails transiently, that request resolves references once, builds one env, folds against exactly that env, and caches neither the env nor the fold; the next request resolves again and recovers. Covered input: a transient on-demand restore failure (a dotnet that can't be spawned). The C# sidecar route shares the retryable flag and is not separately covered. No product code changes.

**First test.** A unit test in crates/lsp/src/semantic.rs, beside the_broad_invalidations_drop_only_an_env_with_an_unrecorded_reader, with write_app_assets and a stub dotnet root. Enable on-demand restore; put a regular, non-executable file named `dotnet` in the stub root; fold App with its assets file present; delete obj/project.assets.json and fold again in a new generation. Assert env_resolutions == 1 and envs_built == 1, and that neither the env nor the fold is cached. Put the assets file back and assert that a third generation recovers. It passes today, so show it can fail: returning FoldEnv::Gone in place of Replaced makes env_resolutions 2.

**Files.** `crates/lsp/src/semantic.rs`

**Suites.** borzoi

**Note.** Make sure the failure really is TransientFailure and not Declined: canonicalise the temp directory, give SdkDiscoveryEnv a home_dir that exists, and have no packages.lock.json. Assert the retryable flag through env_reference_dlls_for_project as a precondition. Test only: don't edit env_still_served, which lsp-confirmed-values rewrites. The test states behaviour that rewrite has to keep, so assert through counts and what is cached, not through type names.

**What the first reader found on 737.** FoldEnv::Replaced(env, retryable) and its uncached branch are in the code, and I found no test in the lsp crate that reaches an env build failing transiently during a refold. The behaviour looks right on reading, so this is a missing test, not a bug. Root cause: No product fault known. crates/lsp/src/semantic.rs::SemanticState::env_still_served and its caller (the cached-fold fast path) have an uncached Replaced branch that no test reaches. Make sure the failure really is TransientFailure and not Declined. restore_inputs declines first if the project directory is not its real path (canonicalize the temp dir), if NuGet's settings have no usable home directory (give SdkDiscoveryEnv a home_dir that exists), if there is a packages.lock.json, or if the global packages folder lies inside the project tree. Assert the retryable flag through env_reference_dlls_for_project as a precondition. Issue 1784 will reorganise this bookkeeping, but the test states behaviour and should survive it. The stamps and caches stream is editing semantic.rs, so expect a textual conflict.
- crates/lsp/src/semantic.rs:1696: Some((env, retryable)) => FoldEnv::Replaced(env, retryable)
- crates/lsp/src/semantic.rs:1883: Some(replaced) => replaced, which reuses the env the fast path built
- crates/lsp/src/semantic.rs:1512: if refs.retryable || EnvInputs::of(refs) != entry.inputs, which drops the entry
- crates/lsp/src/semantic.rs:3853: RestoreOutcome::TransientFailure => 'not caching, will retry'
- crates/lsp/tests/all/evaluation_cutoff.rs:368: assert!(!retryable); the cutoff property only covers stable envs
- crates/lsp/src/restore.rs:875: run_bounded maps any BoundedCommand failure to RunResult::Transient
