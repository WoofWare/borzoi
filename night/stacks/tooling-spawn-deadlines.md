# A child process is bounded, killed with its group, and never mis-signalled

Stack `tooling-spawn-deadlines`. Branch: `claude/night/tooling-spawn-deadlines`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1576, 1392, 1462 and 1391 all rewrite BoundedCommand::run or the waits it calls, and 1606 is the test of the kill path that 1392 changes. 1504 reuses 1392's group kill. 1576 goes first because it separates the deadline arithmetic from the blocking calls, and the later tickets edit that code.

**Watch out for:**

- Foundation 1300's S12 stage makes sdk_host.rs::ask_on_unix take a deadline and drops the sum of the two old ones. ask_on_unix is the only caller of observed.rs::run_bounded, so 1391 must keep that function's signature and stay out of sdk_host.rs. S12 also rewrites ResidentHostfxr::ask, which reads ResidentChild's failures: this stack changes no signature it uses.
- Foundation 1300's S5 stage and lsp's 1622 change how restore.rs builds its command. 1391 only adds a setter call where it is run, so a conflict is one line.
- Foundation 1784's S3 stage and lsp's 745 and 841 edit crates/lsp/src/observed.rs, in other functions.
- The oracle sandbox stream (PR 1773, then #1735 and #1736) runs its child through BoundedCommand and will add a resident sandboxed child. Tell it that 1392 puts each child in its own process group. The macOS sandbox tests have to be run on a Mac before 1392 lands.

## 1. The deadline arithmetic is tested with chosen instants

Issue: [1576](https://github.com/WoofWare/borzoi/issues/1576). Size M. Value: foundation.

**Claim.** In BoundedCommand::run and ResidentChild::ask, every wait is given exactly the one deadline (start + budget) minus the instant at which that wait begins, or zero if past it. That covers the exit poll, the stdout, stderr and stdin-writer collections, the request write and the response. An event that arrives inside its wait is always accepted, and a wait that ends empty at the deadline is a wedge or a missed deadline. Observable behaviour does not change. BatchChild in oracle-harness is outside the claim.

**First test.** A new pure unit-test module in crates/spawn (for example src/budget/tests.rs), driving the extracted accounting with synthetic instants and no child or sleep. Smallest case: budget 10 s from t0, the child's exit is reported at t0+7 s, then stdout is requested. The wait must be exactly 3 s. Stdout arriving at t0+9 s must be in the answer, and an empty wait ending at t0+10 s must be Wedged { after: 10 s }. The matching resident case: the write finishes at t0+7 s, so the response wait is 3 s. Then a proptest over budgets and event instants against that formula. Today the test cannot be written, because no function takes the instants. Show it red by mutating the extracted code four ways: a fresh budget after the exit, a doubled remainder, a halved remainder, and a separate 500 ms collection budget.

**Files.** `crates/spawn/src/lib.rs`, `crates/spawn/src/budget.rs`, `crates/spawn/src/budget/tests.rs`, `crates/spawn/src/resident.rs`, `crates/spawn/src/resident/tests.rs`, `crates/spawn/tests/bounded.rs`

**Suites.** borzoi-spawn, borzoi-oracle-harness

**Note.** Prefer data to an injected clock: a small private state machine that takes (now, event) and returns the next step (wait at most d for X, kill and fail, done). `run` and `exchange` become thin loops that carry out the step and report the instant. The exit poll's sleep, left.min(EXIT_POLL), belongs in it too. Give a failed wait its own event, even though it leads to the same answer today, because 1462 above changes what follows it; and leave room for a drain that gave up, for 1391. recv_bounded and in_thread are public and used outside the crate, so keep their signatures. Don't add wall-clock windows; review rejected them.

**What the first reader found on 1576.** BoundedCommand::run, wait_bounded, recv_bounded and ResidentChild::exchange each read Instant::now() inline. No test can choose the instants, so a stretched or renewed budget passes every test. The arithmetic itself is correct today: this is a missing seam plus tests, not a live bug. Root cause: crates/spawn/src/lib.rs::BoundedCommand::run (with wait_bounded and recv_bounded) and crates/spawn/src/resident.rs::ResidentChild::exchange mix the decision of how long to wait, and what an outcome means, with the clock reads and the blocking calls. The sequence of waits cannot be driven by chosen instants. Prefer data over an injected clock: a small private state machine that takes (now, event) and returns the next step (wait at most d for X, kill and fail, done). `run` and `exchange` become thin loops that execute the step and report the instant. The exit poll's sleep, left.min(EXIT_POLL), belongs in it too. recv_bounded and in_thread are public: oracle-harness uses both and the LSP's sidecar uses in_thread, so keep their signatures. Do not add wall-clock windows; the issue records that review rejected them. The thin loop stays covered by the existing one-sided tests. Put it on the same branch as #1606. #1391 and #1392 also edit BoundedCommand::run, so do this first if they are taken.
- crates/spawn/src/lib.rs:305 'let deadline = Instant::now() + timeout;' (in BoundedCommand::run)
- crates/spawn/src/lib.rs, recv_bounded: 'rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))'
- crates/spawn/src/lib.rs, wait_bounded: 'let left = deadline.saturating_duration_since(Instant::now());'
- crates/spawn/src/resident.rs, exchange: 'let left = || until.saturating_duration_since(Instant::now());'
- crates/spawn/src/resident/tests.rs, a_wedged_child_is_killed_at_the_deadline: 'is not checked here: either needs a wall-clock window ... (#1576)'

## 2. A wedged child is killed and reaped before run returns

Issue: [1606](https://github.com/WoofWare/borzoi/issues/1606). Size S. Value: test gap.

**Claim.** When BoundedCommand::run returns Wedged because its child never exited, the calling process has no child left, running or unreaped. This covers the spawned child only; its descendants are 1392.

**First test.** A new case in crates/spawn/tests/bounded.rs, run alone in a child copy of the test binary through the existing copy helper, so that no other test's children exist in the process. In the copy, run `sh -c 'exec sleep 600'` with a 300 ms timeout and expect Wedged. Then call waitpid(-1, null, WNOHANG) and require -1 with ECHILD. This is a test of code that is already right, so it passes today: show it red by replacing the kill/wait arm with an immediate `return Err(wedged())` (waitpid then returns 0), and by killing without the wait (0 or the zombie's pid). The waitpid results are from POSIX semantics, not run.

**Files.** `crates/spawn/tests/bounded.rs`, `crates/spawn/Cargo.toml`, `Cargo.lock`

**Suites.** borzoi-spawn

**Note.** Passing at first is expected here and is not a reason to skip: the red state is the mutation. waitpid needs libc as a dev-dependency; it is already a workspace dependency, so nothing new is vendored. Don't put the child's id in ChildFailure::Wedged, as the issue suggests: that publishes the id of a reaped process. The copy helper sets BORZOI_CHILD_TIMEOUT_SECS to an unreadable value, so split that setting out to keep the helper's name true. Give this case a longer bound than the helper's 60 s. Remove the '#1606' sentence from the existing test's doc.

**What the first reader found on 1606.** run does kill and reap the child before returning Wedged, but the test beside it says outright that this is not checked. A driver that returned on the timeout and left the child running would pass. The test can be written without a product change and without a time window. Root cause: No product defect. crates/spawn/tests/bounded.rs::a_wedged_child_is_reported_no_sooner_than_its_budget checks only the returned value and the elapsed time, never the state of the child process. waitpid needs libc as a dev-dependency of borzoi-spawn; it is already a workspace dependency, so nothing new is vendored, but Cargo.lock's entry for the crate changes. This avoids the issue's suggested route of putting the child's id in ChildFailure::Wedged, which would publish the id of a process that is already reaped. The child exists as soon as spawn returns, so there is no wait for it to start. The copy helper sets BORZOI_CHILD_TIMEOUT_SECS to an unreadable value, which is harmless with an explicit timeout, but split its env setting out so the name stays true. The helper's 60 s bound on the copy is a margin; give this case a longer one. Remove the '#1606' sentence from the existing test's doc. Natural to share a branch with #1576, though neither needs the other.
- crates/spawn/src/lib.rs, BoundedCommand::run: 'let _ = child.kill(); let _ = child.wait(); return Err(wedged());'
- crates/spawn/tests/bounded.rs, a_wedged_child_is_reported_no_sooner_than_its_budget: '(That it is killed and reaped first is not checked here: #1606.)'
- crates/spawn/tests/bounded.rs, run_alone_under_an_unreadable_bound: 'Run the case `name` alone in a copy of this test binary'

## 3. A missed deadline kills the child's whole process group

Issue: [1392](https://github.com/WoofWare/borzoi/issues/1392). Size M. Value: performance.

**Claim.** On Unix, when BoundedCommand::run returns Wedged, every process still in the child's own process group has been sent SIGKILL, both when the child never exited and when it exited but a descendant holds a pipe. A descendant that moved itself to another group or session is not covered, and Windows behaves as today.

**First test.** In crates/spawn/tests/bounded.rs: run `sh -c 'sleep 600 & echo $! > FILE; wait'` with a timeout of a few seconds, FILE in a temp directory. Today it returns Wedged and the sleep whose id is in FILE is still alive (kill(pid, 0) succeeds). Expected: Wedged, and the sleep gone, polled with a generous limit because init reaps it. Add the variant where sh exits at once and the sleep holds stdout.

**Files.** `crates/spawn/src/lib.rs`, `crates/spawn/Cargo.toml`, `crates/spawn/tests/bounded.rs`, `crates/spawn/AGENTS.md`

**Suites.** borzoi-spawn, borzoi-oracle-harness, borzoi

**Note.** Use CommandExt::process_group(0) and libc::kill(-pgid, SIGKILL), and update the 'No dependencies' line of the crate's AGENTS.md. Kill the group before reaping the leader. In the exited-first case try_wait has already reaped it, so the group id could be reused once the group is empty; waitid with WNOWAIT keeps the leader as a zombie until collection ends and closes that gap. Put the group start and group kill in helpers that 1504 can reuse. State two costs in the commit: Ctrl-C on `cargo test`, or an editor killing the server's group, no longer reaches these children; and a killed group may hold an MSBuild worker node that a concurrent build had adopted. On a loaded machine FILE may not be written before the deadline, so the test must retry or fail as inconclusive, never pass.

The oracle sandbox runs its child through BoundedCommand, but its real tests (crates/oracle-harness/tests/sandbox.rs) run on macOS only. On your machine the file holds one test, that the sandbox is unavailable. Say in the commit and in your last message that the macOS sandbox tests were not run with the new process group, so that the maintainer runs them before landing this.

**What the first reader found on 1392.** On a missed deadline `run` kills only the direct child, and no process group is set anywhere in the workspace. A grandchild therefore keeps running and keeps the pipe-draining threads blocked. No other issue or open pull request changes this. Root cause: crates/spawn/src/lib.rs::BoundedCommand::run starts the child in the caller's process group and signals only its process id, and the two paths that wedge after the child's exit signal nobody. Use `CommandExt::process_group(0)` and `libc::kill(-pgid, SIGKILL)`. libc is already a workspace dependency, but the crate's AGENTS.md says 'No dependencies', so update that line. Kill the group before reaping the leader. In the exited-first case `try_wait` has already reaped it, so the group id could in principle be reused once the group is empty; `waitid` with WNOWAIT keeps the leader as a zombie until collection ends and closes that gap. Two costs to state in the pull request: Ctrl-C on `cargo test`, or an editor killing the server's group, no longer reaches these children; and a killed group may hold an MSBuild worker node that a concurrent build had adopted. On a loaded machine FILE may not be written before the deadline, so the test must retry or fail as inconclusive rather than pass. Put the group start and group kill in helpers that 1504 can reuse. Issue 1606 (nothing tests kill-and-reap) is adjacent but not closed by this.
- crates/spawn/src/lib.rs:324 `let _ = child.kill();` then :325 `let _ = child.wait();`
- crates/spawn/src/lib.rs:331 the exit-then-held-pipe path returns `wedged` and kills nothing
- crates/spawn/src/lib.rs:380 'the price of not being able to kill a descendant we never spawned'
- `rg 'process_group|setpgid|killpg|setsid'` over crates and tools finds nothing

## 4. An ignored SIGCHLD is refused, and a lost child is never signalled

Issue: [1462](https://github.com/WoofWare/borzoi/issues/1462). Size M. Value: wrong answer contrived.

**Claim.** On Unix, spawn_serialised refuses with an io::Error, before starting a child, when SIGCHLD is ignored or carries SA_NOCLDWAIT; the borzoi server puts SIGCHLD at its default at startup, so an inherited ignore does not cost it its child processes; and BoundedCommand never signals a child whose wait failed. Another reaper in the process, and a killed child that does not become waitable, remain stated preconditions.

**First test.** Two tests, one for each half. (1) In crates/spawn/tests/bounded.rs, in a child copy of the test binary (the disposition is process-wide): set SIGCHLD to SIG_IGN with libc, then run BoundedCommand::new(sh("exit 0")) with a 60 s timeout. Today, by the code and POSIX wait semantics (not run), the wait fails with ECHILD, the child's freed process id is sent SIGKILL, and the result is Wedged { after: 60s } within moments. Expected: ChildFailure::Spawn saying SIGCHLD is ignored, with no child started. (2) In borzoi's tests, start the real server binary (CARGO_BIN_EXE_borzoi) with SIGCHLD ignored, through `imposing` in crates/lsp/tests/all/sdk_host_signals.rs. Feed it a whole LSP session on stdin and require an answer that needs a child process, for example one that needs the install's hostfxr to confirm the SDK pick. With the refusal in and the reset taken out, that answer must be missing.

**Files.** `crates/spawn/src/lib.rs`, `crates/spawn/src/resident.rs`, `crates/spawn/tests/bounded.rs`, `crates/spawn/AGENTS.md`, `crates/lsp/src/main.rs`, `crates/lsp/tests/all/sdk_host_signals.rs`

**Suites.** borzoi-spawn, borzoi

**Note.** The second test matters because the refusal makes every spawn fail where SIGCHLD is ignored. If the reset is missing or in the wrong place, such a server loses its SDK pick, restore and C# sidecar, and nothing else would notice: sdk_host_signals.rs covers only the `borzoi __hostfxr-serve` child today. No test drives the server binary over stdio yet, so choose the request by taking the reset out and seeing the answer change. If you can't find one in the time, narrow the ticket to `BoundedCommand never signals a child whose wait failed` and leave the refusal out. Don't land the refusal without a reset that a test holds.

After 1392 `never signals` has to cover the group kill as well. In main.rs the reset belongs beside hostfxr_helper::run_if_asked(); default_signals in hostfxr_helper.rs has the sigaction code to copy. The blocking reap of a process stuck in the kernel was judged untestable in the #1455 review: keep it as a stated precondition and say so in the commit, since the issue asks about both.

**What the first reader found on 1462.** Both hazards are still in `BoundedCommand` and `ResidentChild`, stated as crate preconditions that nothing enforces; the hostfxr server no longer has them. The first is testable: an ignored SIGCHLD survives exec, and a wait error is then treated as a wedge and followed by a kill of a process id the kernel may have reused. The second, a blocking reap of a process stuck in the kernel, was judged untestable in the #1455 review and should stay a stated precondition. Root cause: crates/spawn/src/lib.rs::spawn_serialised never checks the disposition its callers' kill and wait depend on, and crates/spawn/src/lib.rs::wait_bounded folds a wait error (ECHILD: the child is no longer ours) into the timeout answer, after which run kills by process id. The issue asks to enforce the preconditions or remove the dependence; this enforces the one that can be tested. When landing, say on the issue that the blocking reap stays a stated precondition, or split it out, rather than closing it silently. In main.rs the reset belongs beside `hostfxr_helper::run_if_asked()`; `default_signals` in hostfxr_helper.rs has the sigaction code to copy. Needs libc in borzoi-spawn, as 1392 does, so update the 'No dependencies' line in its AGENTS.md. Edits the same functions as 1391 and 1392: one branch, in sequence. pidfd was not chosen because it is Linux only.
- crates/spawn/src/lib.rs:416 `Err(_) => return None,` treats a failed wait as wedged
- crates/spawn/src/lib.rs:324 `let _ = child.kill();` follows that path too
- crates/spawn/src/lib.rs:42 'everything here assumes the process does not ignore `SIGCHLD`'
- crates/lsp/src/hostfxr_helper.rs:338 'an ignored `SIGCHLD` would let the kernel reap it first', fixed for the server alone in b2643802a (#1574)
- crates/lsp/src/main.rs:14 `fn main()` sets no signal disposition

## 5. A child that writes without end is stopped at an output budget

Issue: [1391](https://github.com/WoofWare/borzoi/issues/1391). Size M. Value: performance.

**Claim.** A BoundedCommand run holds at most its output budget, in bytes, for each captured pipe. A child that writes more on either pipe is killed and reported as its own ChildFailure variant naming the pipe and the budget, and no prefix of its output is returned. Output of exactly the budget is still an answer. Inherited stderr is not covered.

**First test.** In crates/spawn/tests/bounded.rs: run `sh -c 'while :; do echo x; done'` with a budget of 64 KiB and a 60 s timeout, then the same writing to stderr. The budget setter does not exist yet, so the test first fails to compile. The behaviour it replaces: today the run collects output until the deadline and returns Wedged. Expected: the new too-much-output failure, naming the pipe. Pair it with a child that writes exactly the budget, which must return Ok with every byte.

**Files.** `crates/spawn/src/lib.rs`, `crates/spawn/src/budget.rs`, `crates/spawn/tests/bounded.rs`, `crates/spawn/AGENTS.md`, `crates/lsp/src/restore.rs`, `crates/lsp/src/observed.rs`

**Suites.** borzoi-spawn, borzoi-oracle-harness, borzoi

**Note.** Give every command a finite default budget, and make it large (say 1 GiB) because whole-project fcs-dump answers are big; the product callers then set small ones. The restore ignores the output it collects, and the hostfxr helper answers in at most 4096 bytes plus a reason. The exit wait must also watch for a drain that gave up, because a child that ignores SIGPIPE keeps running. `From<ChildFailure> for io::Error` and Display need the new arm. The C# sidecar does not use BoundedCommand, so it is outside this claim whatever the issue says.

In the LSP keep the edit to one setter call in restore.rs::run_bounded and one in observed.rs::run_bounded. The helper's budget goes inside observed.rs::run_bounded, whose only caller is ask_on_unix in sdk_host.rs; say in its doc comment whose budget it is, and leave its signature alone. Don't edit sdk_host.rs: foundation 1300 rewrites ask_on_unix tonight.

**What the first reader found on 1391.** `BoundedCommand::run` still drains both pipes with an unbounded `read_to_end`, and nothing but the deadline stops a child that writes forever. No other issue or open pull request changes this. Root cause: crates/spawn/src/lib.rs::in_thread_drain reads to end of file with no limit, and BoundedCommand::run has no way to learn before the child exits that a drain has given up. Give every command a finite default budget, so no caller is left unbounded, and make it large (say 1 GiB) because whole-project fcs-dump answers are big; the product callers then set small ones. The restore ignores the output it collects, and the hostfxr helper answers in at most 4096 bytes plus a reason. The loop in `wait_bounded` must also watch for a drain that gave up, because a child that ignores SIGPIPE keeps running. `From<ChildFailure> for io::Error` and `Display` need the new arm; stack_probe.rs:146 has a catch-all arm and compiles unchanged. The C# sidecar does not use BoundedCommand now: it calls `spawn_serialised` and reads lines itself (csharp_sidecar/process.rs:429), so it is outside this claim, whatever the issue says. Same file as 1392 and 1462: do them on one branch, in sequence.
- crates/spawn/src/lib.rs:396 `let _ = pipe.read_to_end(&mut buf);`
- crates/spawn/src/lib.rs:331 `let stdout = recv_bounded(&out_rx, deadline).ok_or_else(wedged)?;`
- crates/lsp/src/restore.rs:875 `match BoundedCommand::new(cmd).timeout(RESTORE_DEADLINE).run() {`
- crates/lsp/src/sdk_host.rs:157 `.run_bounded(cmd, HELPER_DEADLINE)`

## 6. Dropping a resident child kills its descendants

Issue: [1504](https://github.com/WoofWare/borzoi/issues/1504). Size S. Value: performance.

**Claim.** On Unix, once a ResidentChild has been dropped or has failed, every process still in the child's process group has been sent SIGKILL, so no such descendant keeps its two worker threads, pipes or buffers. A descendant that left the group stays a stated precondition.

**First test.** In crates/spawn/src/resident/tests.rs, beside a_dropped_child_is_killed: a `sh` child that starts `sleep 600 &` with inherited stdout, answers one request with a frame holding the sleep's process id, then waits. Ask once, drop the child, and poll the existing `alive` helper on that id. Today the sleep stays alive. Expected: gone.

**Files.** `crates/spawn/src/resident.rs`, `crates/spawn/src/resident/tests.rs`

**Suites.** borzoi-spawn, borzoi

**Note.** Lowest priority here: skip it if 1392 was not finished. The issue's own designs (nonblocking pipes with a self-pipe, or poll with a cancellation descriptor) would also cover a descendant that leaves the group, but no consumer needs that. Killing the group also ends a hostfxr fork that is mid-call when its server is dropped. Its answer is no longer wanted by then, but run the sdk_host_serve and sdk_host_signals groups in borzoi.

**What the first reader found on 1504.** The two worker threads still block in plain reads and writes, so a descendant that outlives the child strands them; the code states this as a precondition. The only consumer, the hostfxr server, meets that precondition, so nothing hits it today. Once 1392 adds a group kill, applying it here is a few lines and removes most of the precondition. Root cause: crates/spawn/src/resident.rs::ResidentChild::spawn starts the child in the caller's process group, and its Drop signals only the child's process id, so a descendant holding the pipes keeps `frame::read` or `write_all` blocked. Lowest priority of the four spawn issues: skip it if 1392 stalls. The issue's own designs (nonblocking pipes with a self-pipe, or poll with a cancellation descriptor) would also cover a descendant that leaves the group, but no consumer needs that. Killing the group also ends a hostfxr fork that is mid-call when its server is dropped; the fork's answer is no longer wanted by then, so that looks harmless, but run the sdk_host_serve and sdk_host_signals groups in borzoi.
- crates/spawn/src/resident.rs:26 '(#1504). That costs resources, never a wrong answer.'
- crates/spawn/src/resident.rs:158 `let _ = self.child.kill();` in Drop, the child alone
- crates/lsp/src/sdk_host/resident.rs:49 `use borzoi_spawn::ResidentChild;`, the only consumer outside the crate
