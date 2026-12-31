# #1392 (and #1504): kill a timed-out child's whole process tree

- Branch `claude/kill-the-process-tree-1392`, commit `324c938`, one commit on
  `origin/main` (`8b51c73`). It touches only `borzoi-spawn`.
- Round 2, as you asked: split. This branch is the process tree alone, with
  both round-1 fixes: the failed-reap test now reaps first and asserts that
  no signal follows (`a_failed_reap_is_never_followed_by_a_signal`), and
  `id_t::try_from` returns an error where `id_t` is signed. Ending the
  children on quit is on `claude/end-children-on-quit-1392` (report
  `1392-quit`), which this branch must land with.
- Checked on `324c938`: fmt, clippy (`borzoi-spawn`, with and without
  features), strict rustdoc, `cargo test -p borzoi-spawn` (36 + 16 + 3).

## Rounds 3 to 5: no test signals, or names, a process that isn't its own child

Every test of the crate that left work running, or checked a child after
its reap, now uses one helper (`tests/jobs/mod.rs`, shared by the unit and
integration tests, and by `1392-quit`'s server test through `#[path]`): the
reviewer's named pipe, as you sent it. `Job::new` creates `alive`, makes the
FIFO `life` and opens it for reading without blocking, before anything
starts. The job opens `life` with `3<>`, writes `started`, runs until
`alive` is gone or 600 turns of 0.1 s pass, then writes `e`. Once `started`
is there: `EAGAIN` is running, `e` then end of file is "ended by itself",
end of file without `e` is "killed". "Kept running" is: running now, and
"ended by itself" once `alive` is removed. `Job::WATCH` makes a child script
itself the job (its first act opens the pipe), which replaces the resident
tests' `kill -0` on a reaped ID. `run_here` is the same protocol in Rust,
for a copy of a test binary that is the job. The beat, `finished` and every
clock that decided "killed" are gone.

- The escaped descendant writes `started` only after `setsid`, and the test
  now requires that it kept running and ends by itself once let go.
- New: `a_stopped_job_reads_as_running` (a SIGSTOPped job, the test's own
  child, reads as running, then ends by itself after SIGCONT).
- Undo check: without the `killpg`, both time-out tests and the resident
  drop test fail with `left: ByItself, right: Killed`, from the pipe.

Round 6: `Job::WATCH` is now `Job::watch(script)`, which wraps the script:
open the pipe, write `started`, run the script (no `exec` in any of them:
`cat`, `sleep`), then write `e`. So a child that ends by itself because its
input closed reads "ended by itself", and only a kill leaves no `e`. The
oversized-request and drop tests also check that the child was reaped:
`waitpid(id, WNOHANG)` gives `ECHILD` (it sends nothing, and the child was
the test's own). The stopped-job test runs its loop in the watched shell
itself, so the stopped process is the one holding the pipe. Undo check: a
resident `Drop` that only closes the child's input and reaps fails both
those tests (`ByItself`), and six other resident tests.

## What it claims

`BoundedCommand` and `ResidentChild` start the child as the leader of a
process group of its own (`tree::Tree`). When they give up on the child, they
kill the whole group, and they never signal a group whose number may have been
reused:
- **Seeing the exit.** `Tree::has_exited` uses `waitid(P_PID, WEXITED |
  WNOHANG | WNOWAIT)`. Only `CLD_EXITED`, `CLD_KILLED` or `CLD_DUMPED`
  counts, so a stopped child isn't taken for an exited one. The child stays a
  zombie, which keeps its ID, and so its group's.
- **Giving up.** `Tree::end` kills the group (`killpg`, SIGKILL) and the
  child, then reaps it. It runs at the deadline (child still running), when
  the child has exited but a descendant still holds a pipe at the deadline,
  when a resident ask fails, and on drop.
- **After the reap.** After `end` or `reap`, a `Tree` never signals again,
  even if the reap failed (someone else reaped the child, so its ID may be
  another process's).
- **No one else reaps the child.** `Tree` keeps the `Child` private: only
  `end` and `reap` reap it.

**A run that finishes kills nothing,** as before. I first killed the group on
every exit too. The subagent showed that this breaks a concurrent build: an
MSBuild node (or `VBCSCompiler`) left by our `dotnet build` stays in our group,
another build borrows it, and killing it fails that build with MSB4166. It
reproduced this with the real `BoundedCommand`. So only giving up kills.

**What callers see.** Nothing changes except that nothing is left running
after a time-out or a failed or dropped resident child. Every existing
`borzoi-spawn` test passes unchanged; the one I rewrote,
`run_times_out_if_a_descendant_keeps_an_output_pipe_open`, keeps its timing
assertions and now also checks that the descendant is gone.

**Not claimed:**
- A descendant that leaves the group (`setsid`, `setpgid`) is beyond our
  reach; a test pins that its pipe still ends the run at the deadline.
- In a group of its own, the child can't read the terminal (stdin is always
  piped, so only `/dev/tty` matters), and misses the terminal's Ctrl-C. The
  second branch makes the server end its children itself; a process that
  doesn't ask for that (a test binary) leaves a child running on Ctrl-C.
- Off Unix, only the child is killed, as before.
- #1504's worker threads: they end once nothing holds the pipes, which is
  now so for every descendant in the group. A descendant that left the group
  can still strand them; I didn't make the workers cancellable.

## How I know (round 1)

Round 1's tests, each first seen failing before the fix: a time-out kills a
waiting wrapper's job (#1392); a descendant holding stdout or stderr is
`Wedged` at the deadline and then gone; one in its own session still meets
the deadline; a finished child's job keeps running; dropping a resident
child kills what it started (#1504); and in `tree`, an exit seen without
reaping (`ps` shows `Z`), the child leading its own group, a stopped child
not taken for exited, and `reap` killing nothing. Undoing `process_group(0)`,
`WNOWAIT`, the `killpg`, or `reap`'s killing nothing each failed tests.
Killing on time-out and on the resident drop each survive alone, because
`Tree`'s own `Drop` ends the child the same way. An early mutation run
showed that `Tree` handing out `&mut Child` let code reap behind its back, so
it no longer does.

## The search for wrong answers (round 1)

A fresh subagent, given the code and the issues but not my reasoning, found
four things, all fixed: killing the group on every exit broke concurrent
builds (MSB4166, reproduced), so only giving up kills; a failed reap allowed a
second `killpg`; macOS's `waitid` may report a stopped child (Go issue 19314),
so `si_code` is checked; and the docs overstated the resident kill. It also
found that Ctrl-C no longer reaches the child, which round 2 handles. Held
up: no signal after a reap on any path, `waitid` on Linux, the `pre_exec`
callers.

## macOS

You ran `cargo test -p borzoi-spawn` on macOS after round 1: all 55 passed.
Round 2 adds nothing platform-specific: a checked conversion, and a test that
now reaps before it ends.

## Checks

Round 1 (`c084a8c`) passed fmt, clippy, strict rustdoc and the whole
workspace's tests (823 + 1262 + 9 in the LSP, every other binary). Round 2
(`1f8e8e2`) changed only `tree.rs`'s conversion and one test, and passed the
checks above.

## Not checked

- macOS (above), and Windows.
- The corpus sweeps and `tools/ci/project-corpus-gate.sh`: the change can't
  move what the server answers, only what is left running.
- A long soak of concurrent `dotnet build`s through `BoundedCommand`: the
  subagent's run of one was spoiled by the full disk.

## Follow-ups worth an issue

- Kill the children when the parent dies of SIGKILL (Linux
  `PR_SET_PDEATHSIG`; no macOS equivalent).
- #1504's remaining part: cancellable resident workers, for a descendant that
  leaves the group.
