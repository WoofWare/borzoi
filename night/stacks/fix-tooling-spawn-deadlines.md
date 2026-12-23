# Fix what the review found in `tooling-spawn-deadlines`

Stack `fix-tooling-spawn-deadlines`. Branch: `claude/night/fix-tooling-spawn-deadlines`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/tooling-spawn-deadlines.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/tooling-spawn-deadlines` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/tooling-spawn-deadlines
    git switch -c claude/night/fix-tooling-spawn-deadlines FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of tooling-spawn-deadlines`, so the coordinator knows you have finished.

## 1. No test checks that a lost child is not signalled, though the test's name and doc say so

R3: a test checks less than it claims. In `7cff2288f`, at `crates/spawn/tests/bounded.rs:502`.

**What goes wrong.** Add `group::kill_group(&mut child);` before the return in `run`'s `RunStep::Lost` arm (lib.rs:503). That is the hazard #1462 is about: a SIGKILL to a freed process id and group id. In `a_child_reaped_unwaited_is_lost_and_not_signalled` the child has already been reaped and nothing else is in its group. Both kills therefore fail with ESRCH, and `kill_group` ignores their results. `run` still returns `Lost(ECHILD)`, so the test passes. The commit's other changed path, the final reap at lib.rs:514, is reached by no test with a failed wait. Restoring the old `kill_group` + `Wedged` there would go unnoticed too. The test should fail when a lost child is signalled, or stop saying that it checks this. I found this by reading; I ran nothing.

**Evidence.** bounded.rs:496-502: the doc says the child 'is reported lost, not wedged, and is not killed', and the name ends `_is_lost_and_not_signalled`. The only assertion on the outcome is bounded.rs:529: `matches!(&err, ChildFailure::Lost(e) if e.raw_os_error() == Some(libc::ECHILD))`. The script is `cat "$1" >/dev/null`, which leaves no group member that a stray group kill would hit. budget/tests.rs `a_failed_wait_loses_the_child` ('it is not killed') checks only that the step is `RunStep::Lost`, not what `run` does with that step. group.rs `kill_group` discards both results. A search for `ChildFailure::Lost` in crates/spawn's tests finds only bounded.rs:529. The commit message's stated red state is 'Red (Wedged) when WaitFailed leads to the wedge again', which is the returned value, not the signal.

**Suggested fix.** Rename the test to `a_child_reaped_unwaited_is_lost` and drop 'and is not killed' from its doc and 'it is not killed' from the budget test's doc. To keep the claim instead, have the script first background a `sleep` with its output redirected to /dev/null, which stays in the child's group. Then assert with the existing `running` helper that the sleep is still running after `Lost`, and kill it.

**Second reader.** Confirmed by reading; not run. In the copy, SIGCHLD is set to SIG_IGN before the FIFO is closed, so the kernel reaps `sh` (and `cat` has ended) before `group::exited` returns ECHILD. If the `RunStep::Lost` arm (lib.rs:503) called `group::kill_group(&mut child)`, `kill(-leader)` and `child.kill()` would find no such process or group. `kill_group` discards both results, so `run` would still return `Lost(ECHILD)`. The test's only assertion on the outcome (bounded.rs:529) would pass. No other test covers this: budget/tests.rs `a_failed_wait_loses_the_child` checks only that the pure machine yields `RunStep::Lost`, though its doc also says 'it is not killed'. `ChildFailure::Lost` appears in no other test, so a failed final reap at lib.rs:514 is untested too. 'Never signals a child whose wait failed' is a headline claim of #1462, and the test's name and doc say it is checked. The product code itself is correct: neither Lost path signals. The commit message states its red state honestly (Wedged when WaitFailed leads to the wedge), so the defect is only the test's overclaim. Applying the mutation and running the test would settle it finally.

## 2. Two comments that now cover ResidentChild describe only BoundedCommand's behaviour

R4: tidiness. In `8854e3123`, at `crates/spawn/src/lib.rs:58`.

**What goes wrong.** (1) A resident hostfxr server sits idle between asks while borzoi lives. The crate docs' process-group paragraph, which this commit extends to `ResidentChild`, says of a child in its own group that 'While this process lives, the run's deadline ends it'. No deadline runs for an idle resident child: only a failed ask or its drop ends it. (2) `kill_group`'s doc says it 'is called only while the last wait for `child` succeeded'. This commit adds two callers, `ResidentChild::drop` and the thread-start failure path in `spawn`, that make no wait before calling it.

**Evidence.** lib.rs:53-62: 'On Unix a [`BoundedCommand`]'s child, and a [`ResidentChild`], leads a process group of its own ... While this process lives, the run's deadline ends it; once this process is gone, nothing does'. group.rs:25-28: '`child` must be unreaped, so it is called only while the last wait for `child` succeeded'. resident.rs `Drop`: 'Nothing here waits for the child before this', followed by `group::kill_group(&mut self.child)`. The `if let Err(e) = started` arm in `ResidentChild::spawn` also calls `kill_group` with no earlier wait.

**Suggested fix.** In lib.rs say 'the run's deadline, or a resident child's drop, ends it'. In group.rs say '`child` must be unreaped: never call it once a wait for `child` has failed'.

**Second reader.** Part 1 is clear. Commit 8854e3123 added `ResidentChild` to the subject of the 'Process groups' paragraph but left its ending: a child in its own group misses the terminal's signals, and 'While this process lives, the run's deadline ends it'. A `ResidentChild` has no run and no lifetime deadline. `Exchange` bounds only an `ask` in progress, so an idle resident child is ended only by a failed ask or by `Drop` (resident.rs:177-185). Part 2 is weaker but also true. `kill_group`'s doc (group.rs:26-27) says it 'is called only while the last wait for `child` succeeded'. The two callers this commit adds, `Drop` and the thread-start failure arm at resident.rs:89-92, make no earlier wait, and `Drop`'s own doc says 'Nothing here waits for the child before this'. The real precondition, that the child is unreaped, still holds at both, and the doc's explanation after the colon points to the right rule. So this is comment wording only, with no wrong behaviour.

## 3. RunEvent::GaveUp's doc leaves out the case the shared channel was added for

R4: tidiness. In `3efe58fdd`, at `crates/spawn/src/budget.rs:59`.

**What goes wrong.** Run `(trap '' PIPE; while :; do echo x; done >&2) & exit 0`. The child exits, `run` awaits stdout, and stderr's drain gives up. `Outputs::collect(Pipe::Stdout, ..)` then reports `GaveUp(Pipe::Stderr)`, which is not the awaited collection. The variant's doc says the event comes only 'in the exit poll, or as the awaited collection'. A reader who trusts it could narrow the `Collecting(Stdout | Stderr), GaveUp(pipe)` arm to the awaited pipe, and this input would then panic with 'a bounded run reported ...'.

**Evidence.** budget.rs:59-61: 'The drain of this pipe gave up, past the output budget: in the exit poll, or as the awaited collection.' lib.rs:668-670: `match drained.recv_timeout(wait) { Ok(next) => match self.keep(next) { Some(gave_up) => RunEvent::GaveUp(gave_up)`, whichever pipe was awaited. bounded.rs's descendant cases rely on this: 'the give-up must be seen while the held pipe's output is awaited'.

**Suggested fix.** Change the doc to 'in the exit poll, or while either output is awaited'.

**Second reader.** The doc at budget.rs:59-60 limits the event to 'in the exit poll, or as the awaited collection'. Both drains share one channel, and `Outputs::collect` (lib.rs:668-670) returns `RunEvent::GaveUp(gave_up)` for whichever pipe gave up, whatever pipe was awaited. In the scenario, the child exits, `run` awaits stdout, which the descendant holds open, and stderr's drain can then report `GaveUp(Stderr)` during that wait. That is neither of the two cases the doc lists. The machine's arm at lines 136-139 deliberately accepts any pipe while Stdout or Stderr is awaited, and the commit message names this case as the reason for the shared channel. Behaviour is correct. The harm is smaller than the report suggests, because narrowing the arm would probably be caught by the descendant case in bounded.rs whenever the give-up lands after the exit poll. The unit test in budget/tests.rs covers only the awaited pipe giving up, so it would not catch it. It is a comment inaccuracy.

